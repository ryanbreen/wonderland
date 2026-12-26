<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/addr2line.1. Do not edit it by hand. -->

# addr2line

Map an ELF address to a source location.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in all of its [4 test cases](../../userland/addr2line/suite).

> [!NOTE]
> **What's missing:** 32-bit and big-endian files.
>
> **Limits:** The reader handles little-endian ELF64 with embedded, uncompressed DWARF line programs. Function and inline ranges use contiguous PC intervals. Split debug files, range lists, and response files are unsupported.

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

Supply hexadecimal addresses, symbol names, or symbols followed by a plus sign and an offset. Without arguments, enter one address per line on standard input. Each answer gives the source path and line number. An unknown path appears as two question marks. An unknown line appears as zero.

## Options

- **`-e FILE`**, **`--exe=FILE`**\
  Read FILE instead of a.out.

- **`-j NAME`**, **`--section=NAME`**\
  Start counting at the beginning of section NAME.

- **`-a`**, **`--addresses`**\
  Print each input address in hexadecimal.

- **`-f`**, **`--functions`**\
  Include the function name when available.

- **`-C`**, **`--demangle[=STYLE]`**\
  Decode Itanium C++ names with auto or gnu-v3.

- **`-i`**, **`--inlines`**\
  Follow an inline call back through its enclosing functions.

- **`-s`**, **`--basenames`**\
  Remove directories from file names.

- **`-p`**, **`--pretty-print`**\
  Keep the address, function, and location together on one line.

- **`-b FORMAT`**, **`--target=FORMAT`**\
  Require elf64-little, elf64-littleaarch64, or elf64-x86-64.

- **`-r`**, **`-R`**\
  Raise or restore the C++ nesting limit.

- **`-H`**, **`-V`**\
  Print usage or the version.

## Related

[c++filt(1)](c++filt.md), [nm(1)](nm.md), [readelf(1)](readelf.md)

[Manual page](../../userland/man/pages/man1/addr2line.1) · [All commands](README.md)
