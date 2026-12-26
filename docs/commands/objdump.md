<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/objdump.1. Do not edit it by hand. -->

# objdump

Display ELF headers, tables, instructions, and bytes.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in 47 of its [48 test cases](../../userland/objdump/suite).

> [!NOTE]
> **What's missing:** Disassembly for processors other than AArch64, and most SVE and SME instructions. 32-bit and big-endian files. [Limits](#limits) has more.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Limits](#limits) · [Reports](#reports) · [Debugging data](#debugging-data) · [Disassembly](#disassembly) · [Related](#related)

## Examples

Show the instructions of an object file.

```sh
objdump -d app.o
```

List its sections.

```sh
objdump -h app.o
```

## Usage

```
objdump [OPTIONS] [FILE ...]
```

Use one or more report options. With no file, read a.out. Report archive members in order under their archive name. Private headers include version definitions and the requirements of each dependency. The GNU property segment appears under its numeric type, 0x6474e553. Use readelf `-n` to inspect its AArch64 feature flags. Dynamic symbol rows put required and hidden versions in parentheses. An operand `@FILE` is replaced with the words in FILE.

## Limits

This command reads little-endian ELF64 files. Disassembly covers the base, floating-point, and Advanced SIMD instructions of AArch64, and two groups of SVE instructions: multiplication by an indexed element, and predicated multiply-accumulate. Other SVE and SME instructions appear as `.inst` with their encoding, and sections of other machines are not disassembled. Stabs are written as they are stored, without decoding their types. Private reports by name (`-P`) have no form for ELF files.

## Reports

- **`-a`**, **`--archive-headers`**\
  Include member permissions, ownership, size, and modification time.

- **`-f`**, **`-h`**, **`-p`**, **`-x`**\
  Display the file summary, section list, private headers, or combined header reports.

- **`-t`**, **`-T`**, **`-C`**\
  Show ordinary or dynamic symbols. Add `-C` to decode Itanium C++ names, and `--special-syms` to include mapping symbols such as `$x`.

- **`-r`**, **`-R`**\
  List section or dynamic relocations. With `-d`, print each beside its instruction.

- **`-s`**, **`-j NAME`**\
  Print section bytes. Repeat `-j` to restrict output to named sections. Add `-Z` to expand compressed sections first.

- **`-d`**, **`--disassemble[=SYMBOL]`**, **`-D`**\
  Write the A64 instructions of the sections that hold code, of one symbol, or of every section.

- **`-S`**, **`--source`**, **`--source-comment[=TEXT]`**\
  Disassemble, with the source lines of each instruction where the debugging data and the source files are found. The second form puts TEXT before each line.

- **`-g`**, **`-e`**, **`-W[LETTERS]`**, **`--dwarf[=NAMES]`**\
  Write DWARF debugging data. The help lists the letters and names of the parts. `-g` and `-e` write every part.

- **`-G`**, **`--ctf[=SECTION]`**, **`--sframe[=SECTION]`**\
  Write the entries of a `.stab` section, CTF type data, or SFrame unwind data.

- **`-i`**, **`--info`**\
  List the formats and machines that this command knows.

## Debugging data

- **`-WK`**, **`-WN`**\
  Read the files that debugging links name (the default), or only the named file. Source lines (`-l` and `-S`) come from a linked file either way.

- **`-L`**, **`--process-links`**\
  Give the other reports on the linked files too.

- **`--dwarf-depth=N`**, **`--dwarf-start=N`**\
  Leave out entries at depth N or more, or start at the entry with offset N.

- **`--ctf-parent=NAME`**\
  Name the CTF archive member that holds shared types.

## Disassembly

- **`--start-address=N`**, **`--stop-address=N`**\
  Limit dumps and relocations to addresses from the first bound up to, but excluding, the second.

- **`--adjust-vma=N`**\
  Add N to every address.

- **`-M WORDS`**\
  Write the preferred aliases (aliases, the default) or the base instructions (no-aliases), and turn notes on doubtful encodings on or off (notes, no-notes).

- **`-l`**, **`--inlines`**\
  Print the function, source file, and line, and with `--inlines` the calls that were inlined there.

- **`-I DIR`**, **`--prefix=DIR`**, **`--prefix-strip=N`**, **`--file-start-context`**\
  Look for source files in DIR too, put DIR before absolute paths after dropping N leading directories, or show each source file from its first line on.

- **`-z`**, **`-F`**, **`-w`**\
  Show runs of zeros in full, add file offsets to symbols, or keep long lines whole.

- **`--prefix-addresses`**, **`--no-addresses`**, **`--show-raw-insn`**, **`--no-show-raw-insn`**\
  Choose what goes before each instruction.

- **`--insn-width=N`**, **`--show-all-symbols`**\
  Set the bytes on each line, or show every symbol at an address.

- **`--visualize-jumps[=color|extended-color|off]`**\
  Draw a line from each jump to its target.

- **`--disassembler-color=off|terminal|on|extended`**\
  Color the parts of each instruction.

- **`-b FORMAT`**, **`-m NAME`**, **`-EB`**, **`-EL`**\
  Name the object format or machine, which ELF files tell on their own, or the byte order of the data between instructions. A64 instructions are always little-endian.

- **`-U MODE`**, **`--unicode=MODE`**\
  Choose how to show characters outside ASCII, as [nm(1)](nm.md) does.

## Related

[readelf(1)](readelf.md), [nm(1)](nm.md), [objcopy(1)](objcopy.md), [addr2line(1)](addr2line.md)

[Manual page](../../userland/man/pages/man1/objdump.1) · [All commands](README.md)
