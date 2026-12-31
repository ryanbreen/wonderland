<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/readelf.1. Do not edit it by hand. -->

# readelf

Inspect ELF files.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in all of its [60 test cases](../../userland/readelf/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Section contents](#section-contents) · [Debugging data](#debugging-data) · [Names and layout](#names-and-layout) · [Related](#related)

## Examples

Show what kind of program a file is.

```sh
readelf -h app
```

Show the libraries that it needs.

```sh
readelf -d app
```

## Usage

```
readelf [OPTIONS] FILE ...
```

Select one or more reports for each file. Files may have 32 or 64 bits, either byte order, and any processor. The offsets of tables are checked against the file size. Each archive member has its own heading. Dynamic symbols and relocation references include version names when available. An operand `@FILE` is replaced with the words in FILE.

## Options

- **`-V`**, **`--version-info`**\
  Show symbol version indices, definitions with their parents, and the versions required from each library.

- **`-c`**, **`--archive-index`**\
  Group the archive index by member and show member header offsets.

- **`-h`**, **`-l`**, **`-S`**, **`-e`**\
  Show the ELF header, program headers, section headers, or all three. Use `-W` to keep header entries on one line.

- **`-t`**, **`--section-details`**\
  Show the section headers with their flags by name.

- **`-g`**, **`--section-groups`**\
  Show each section group with its signature and members.

- **`-s`**, **`--dyn-syms`**, **`--lto-syms`**\
  List symbols, select the dynamic symbol table alone, or list the symbols that the compiler keeps for link-time optimization. Use `-C` for C++ and Rust names.

- **`-d`**, **`-n`**, **`-r`**\
  Show dynamic entries, notes, or relocations. On AArch64, the dynamic report identifies PLT and variant calling convention tags, and the notes report lists processor features in GNU property notes. For RELR, each table word appears beside the locations it relocates. An address in an allocated section shows the nearest preceding or matching symbol and its offset, falling back to the section name and offset. Unrecognized relocation types appear as UNKNOWN.

- **`-D`**, **`--use-dynamic`**\
  Find symbols, relocations, and their versions through the dynamic segment, not the section headers. `-V` still reports the version sections only, and `--dyn-syms` the dynamic symbol section only, so it prints nothing for a file without section headers. Use `-Ds` to list the dynamic symbols of such a file.

- **`-I`**, **`--histogram`**\
  Show the lengths of the chains in the symbol hash tables.

- **`-u`**, **`-A`**\
  Show the unwind tables or the build attributes of 32-bit Arm files. Files for other processors here have neither; use `-wf` for the frame data.

- **`-L`**, **`--lint`**, **`--enable-checks`**\
  Warn about sections that look wrong. Alone, it also gives every report.

- **`-a`**\
  Combine the available reports.

## Limits

The names of relocations, flags, and notes are those of Arm and x86 processors. Files of other processors are read, and what is special to their processor appears as a number. This command does not fetch debug information from servers. Compressed debugging sections are expanded up to 1 GiB for one, and 2 GiB for all. Names that hold characters outside ASCII are cut at a whole character.

## Section contents

- **`-x SECTION`**, **`-p SECTION`**, **`-R SECTION`**, **`-j SECTION`**\
  Dump bytes in hexadecimal, list strings with their offsets, dump bytes with their relocations applied, or use the form that suits the section's type. Select a section by name or decimal index. Add `-z` to expand a compressed section first.

- **`--ctf=SECTION`**, **`--ctf-symbols=SECTION`**, **`--ctf-strings=SECTION`**, **`--ctf-parent=NAME`**\
  Show CTF type data, and name the sections and the archive member it refers to.

- **`--sframe[=SECTION]`**\
  Show SFrame unwind data.

## Debugging data

- **`-w[LETTERS]`**, **`--debug-dump[=NAMES]`**\
  Show DWARF debugging data. The help lists the letters and names of the parts.

- **`-wK`**, **`-wN`**, **`-P`**\
  Read the files that debugging links name (the default), read only the named file, or give the other reports on the linked files too.

- **`--dwarf-depth=N`**, **`--dwarf-start=N`**\
  Leave out entries at depth N or more, or start at the entry with offset N.

## Names and layout

- **`-X`**, **`--no-extra-sym-info`**\
  Add the section name to each symbol, or leave it out.

- **`--sym-base=BASE`**\
  Show symbol sizes in base 8, 10, or 16, or in decimal and then hexadecimal (0).

- **`--no-demangle`**, **`--recurse-limit`**, **`--no-recurse-limit`**\
  Keep names as they are stored, or choose how deeply `-C` may decode them.

- **`-U MODE`**, **`--unicode=MODE`**\
  Choose how to show characters outside ASCII, as [nm(1)](nm.md) does.

- **`-T`**, **`-W`**\
  Cut long names without the mark \[...], or do not cut names or split lines.

## Related

[objdump(1)](objdump.md), [nm(1)](nm.md), [objcopy(1)](objcopy.md)

[Manual page](../../userland/man/pages/man1/readelf.1) · [All commands](README.md)
