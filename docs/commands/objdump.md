<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/objdump.1. Do not edit it by hand. -->

# objdump

Display ELF headers, tables, instructions, and bytes.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in all of its [79 test cases](../../userland/objdump/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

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

Read a boot sector as 16-bit code, from the address that it runs at.

```sh
objdump -D -b binary -m i8086 --adjust-vma=0x7c00 boot.bin
```

## Usage

```
objdump [OPTIONS] [FILE ...]
```

Use one or more report options. With no file, read a.out. Report archive members in order under their archive name. Files may have 32 or 64 bits and either byte order. Private headers include version definitions and the requirements of each dependency. The GNU property segment appears under its numeric type, 0x6474e553. Use readelf `-n` to inspect its AArch64 feature flags. Dynamic symbol rows put required and hidden versions in parentheses. An operand `@FILE` is replaced with the words in FILE.

## Limits

This command disassembles the code of Arm and x86 processors. Other processors are left out on purpose. The other reports work on their ELF files too. Of the x86 instructions, APX (the REX2 prefix, the registers r16 to r31, and the promoted forms) is not read. Of 32-bit Arm, the coprocessor extensions FPA and iWMMXt and the newer M-profile extensions appear as plain coprocessor or undefined instructions. An encoding that the manual calls unpredictable has no mark. The formats are ELF and binary, so `-b` ihex and `-b` srec are refused. Stabs are written as they are stored, without decoding their types. Compressed debugging sections are expanded up to 1 GiB for one, and 2 GiB for all. Private reports by name (`-P`) have no form for ELF files.

## Reports

- **`-a`**, **`--archive-headers`**\
  Include member permissions, ownership, size, and modification time.

- **`-f`**, **`-h`**, **`-p`**, **`-x`**\
  Display the file summary, section list, private headers, or combined header reports.

- **`-t`**, **`-T`**, **`-C`**\
  Show ordinary or dynamic symbols. Add `-C` to decode C++ and Rust names, and `--special-syms` to include mapping symbols such as `$x`.

- **`-r`**, **`-R`**\
  List section or dynamic relocations. With `-d`, print each beside its instruction.

- **`-s`**, **`-j NAME`**\
  Print section bytes. Repeat `-j` to restrict output to named sections. Add `-Z` to expand compressed sections first.

- **`-d`**, **`--disassemble[=SYMBOL]`**, **`-D`**\
  Write the instructions of the sections that hold code, of one symbol, or of every section. The code may be for AArch64, for 32-bit Arm (A32 and T32), or for x86 of 16, 32, and 64 bits.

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
  Choose how to write the instructions, in words with commas between them.

  For AArch64: the preferred aliases (aliases, the default) or the base instructions (no-aliases), and notes on doubtful encodings (notes, no-notes).

  For x86: the syntax (att, the default, or intel), the mnemonics alone (att-mnemonic, intel-mnemonic), the mode (x86-64, i386, i8086), the sizes that hold without a prefix (addr64, addr32, addr16, data32, data16), and suffix, which always gives AT&T mnemonics their size.

  For 32-bit Arm: the names of the registers (reg-names-gcc, the default, reg-names-std, reg-names-raw, reg-names-apcs, reg-names-atpcs, or reg-names-special-atpcs), and force-thumb, which reads all code as T32. Without it, the mapping symbols of the file tell which code is T32.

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

- **`-b FORMAT`**, **`-m NAME`**\
  Name the object format or the machine, which ELF files tell on their own. With `-b` binary, any file is one section of plain bytes with the name `.data`, and `-m` tells whose code `-D` reads there: aarch64, arm, i386, i386:x86-64, i8086, or another name of these processors. i386:intel and i386:x86-64:intel choose the syntax too.

- **`-EB`**, **`-EL`**\
  Say that 32-bit Arm code, and the data between instructions, starts with the high or the low byte. A64 instructions always start with the low byte.

- **`-U MODE`**, **`--unicode=MODE`**\
  Choose how to show characters outside ASCII, as [nm(1)](nm.md) does.

## Related

[readelf(1)](readelf.md), [nm(1)](nm.md), [objcopy(1)](objcopy.md), [addr2line(1)](addr2line.md)

[Manual page](../../userland/man/pages/man1/objdump.1) · [All commands](README.md)
