<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/objcopy.1. Do not edit it by hand. -->

# objcopy

Copy ELF objects and transform sections or symbols.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in all of its [49 test cases](../../userland/objcopy/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Usage](#usage) · [Formats](#formats) · [Sections](#sections) · [Addresses](#addresses) · [Symbols](#symbols) · [Files](#files) · [Limits](#limits) · [Related](#related)

## Usage

```
objcopy [OPTION ...] INPUT [OUTPUT]
```

Write the edited image to OUTPUT, or replace INPUT if OUTPUT is absent. The complete file is written before it replaces INPUT by rename, so a failure leaves INPUT as it was. A file with several hard links is written in place, and so is one whose owner or attributes a new file cannot get. If that fails, the message names the staged file, which stays. Any other OUTPUT that exists keeps its permissions, and whoever can read it can run it if it is an executable. Loadable segments retain their original positions in executable images. The addresses in the dynamic section do not change, so an executable or a shared library may not load after its dynamic sections are removed or moved. For a regular archive, edit each object and rebuild the symbol index. A member that is not an object is reported and copied as it is. Section names may be patterns. An operand `@FILE` is replaced with the words in FILE.

## Formats

- **`-I binary`**, **`-B ARCH`**\
  Import raw bytes as a relocatable data section. Select the ELF target with `-O`, such as `-O` elf64-littleaarch64, `-O` elf64-x86-64, `-O` elf32-i386, or `-O` elf32-littlearm. `--info` lists the names. The resulting global symbols identify the start, end, and size of the data.

- **`--binary-symbol-prefix=TEXT`**\
  Name those symbols after TEXT, not after the input file.

- **`-O binary`**\
  Produce a flat image in load address order. Use `--gap-fill=N` for the padding byte and `--pad-to=ADDRESS` to extend the last range.

- **`-F FORMAT`**\
  Name the format of both files. With binary, the copy has the input's bytes, even those of an archive. Of `-F`, `-I`, and `-O`, the last to name a side decides. An object file may take the format of the other class. A value that the new class has no room for is an error that names its symbol, section, or relocation. So is a relocation that the other machine has no equal of. A linked file can change its class too, as a 64-bit kernel for a boot loader that reads elf32-i386, but not one with dynamic tables. The code stays as it is. A format for any machine, such as elf64-little, keeps the machine of the input.

- **`-i BREADTH`**, **`--interleave[=BREADTH]`**, **`-b OFFSET`**, **`--interleave-width=WIDTH`**\
  Take WIDTH bytes starting at OFFSET in each group of BREADTH bytes. The default group size is four and the default width is one. An object file with relocations needs `-O` binary for this.

- **`--reverse-bytes=N`**\
  Reverse each group of N bytes in the sections that have contents.

## Sections

- **`-j PATTERN`**, **`-R PATTERN`**, **`--keep-section=PATTERN`**\
  Select sections to copy with `-j`, or exclude them with `-R`. A section that `--keep-section` names stays, whatever else is removed.

- **`--remove-relocations=PATTERN`**\
  Leave out the relocations of matching sections.

- **`--add-section=NAME=FILE`**, **`--update-section=NAME=FILE`**\
  Create or replace a section from FILE. Mapped sections must keep their size.

- **`--dump-section=NAME=FILE`**\
  Save the original contents of NAME separately in FILE.

- **`--rename-section=OLD=NEW[,FLAGS]`**\
  Change a section name and optionally set flags such as alloc, readonly, and code.

- **`--prefix-sections=TEXT`**, **`--prefix-alloc-sections=TEXT`**\
  Put TEXT before every section name, or before those of loaded sections.

- **`--set-section-flags=NAME=FLAGS`**, **`--set-section-alignment=NAME=BYTES`**\
  Replace the flags or the alignment of a section. These flags also win over those that its name implies. The flag large is for x86-64 objects only.

- **`--decompress-debug-sections`**, **`--compress-debug-sections[=TYPE]`**\
  Expand or compress debugging sections. TYPE is none, zlib, zlib-gabi, zlib-gnu, or zstd. A section that would grow stays as it is. A `.zdebug` section whose compression header is missing or cut short takes the `.debug` name, without a warning, unless TYPE is zlib-gnu. Its bytes stay as they are when expanding, and with none and zlib-gnu. The types zlib, zlib-gabi, and zstd compress the renamed section when that saves space.

- **`--only-keep-debug`**, **`--add-gnu-debuglink=FILE`**\
  Use the first option to create a debug companion. Use the second on the stripped copy to record its companion's base name and checksum.

- **`--extract-dwo`**, **`--strip-dwo`**\
  Copy only the sections whose names end in `.dwo`, or leave them out.

- **`--extract-symbol`**\
  Keep the symbols and the section headers, without the contents.

- **`--strip-section-headers`**\
  Leave out the section headers. A linked file can still run.

## Addresses

- **`--set-start=ADDRESS`**, **`--change-start=BYTES`**\
  Set the entry point, or move it. The last change counts.

- **`--change-addresses=BYTES`**\
  Move every section and the entry point. `--adjust-vma` is another name for it.

- **`--change-section-address=NAME{=|+|-}VALUE`**\
  Set or move the addresses of a section. `--change-section-vma` and `--change-section-lma` change only the run address or the load address.

- **`--no-change-warnings`**\
  Do not report a change that names no section.

## Symbols

Each of `--strip-symbol`, `--strip-unneeded-symbol`, `--keep-symbol`, `--keep-global-symbol`, `--localize-symbol`, `--globalize-symbol`, and `--weaken-symbol` has a plural form that reads one name from each line of a file.

- **`-S`**, **`-g`**, **`--strip-unneeded`**\
  Remove static symbols and debugging data with `-S`, just debugging information with `-g`, or also the symbols that linking does not need.

- **`-N NAME`**, **`--strip-unneeded-symbol=NAME`**, **`-K NAME`**\
  Remove a symbol, remove it unless a relocation needs it, or keep it.

- **`-x`**, **`-X`**, **`--keep-file-symbols`**, **`--keep-section-symbols`**\
  Discard local symbols or compiler temporaries, or keep the symbols that name source files or sections.

- **`--redefine-sym=OLD=NEW`**, **`--redefine-syms=FILE`**, **`--prefix-symbols=PREFIX`**\
  Replace one static symbol name, replace the pairs of names in FILE, or prefix each named static symbol.

- **`-L NAME`**, **`--globalize-symbol=NAME`**, **`-W NAME`**\
  Make a static symbol local, global, or weak.

- **`-G NAME`**, **`--localize-hidden`**, **`--weaken`**\
  Make every other global symbol local, every hidden symbol local, or every global symbol weak.

- **`--add-symbol=NAME=[SECTION:]VALUE[,FLAG ...]`**\
  Add a symbol. Flags include global, local, weak, function, and object.

- **`--elf-stt-common=yes|no`**\
  Choose the type of common symbols.

- **`-w`**, **`--wildcard`**\
  Let symbol names be patterns. An initial exclamation mark excludes the names that match.

## Files

- **`-p`**\
  Copy access and modification times from the input.

- **`-D`**, **`-U`**\
  Write archives without dates, owners, and modes (the default), or keep them.

- **`-v`**, **`--verbose`**\
  Name each file as it is written.

- **`--info`**\
  List the formats, and exit.

## Limits

This command edits ELF files, of 32 and 64 bits and of both byte orders, and regular archives of them. Input and output must fit in memory. Between i386 and x86-64, only absolute and relative relocations of 8, 16, and 32 bits are translated. Loading plugins, coalescing notes (`-M`), and writing object formats other than ELF and binary are unsupported. ELF puts no character before symbol names, so `--change-leading-char` and `--remove-leading-char` have no effect. What follows the end of the ELF file, such as the signature of a kernel module, is dropped, as the original does. On macOS, a new file does not get the access control list of the old one.

Some cases differ from GNU objcopy 2.44:

- **A loaded section that is removed from a linked file**\
  The program headers stay as they were, and the dynamic symbols get the new section numbers. GNU objcopy writes the headers anew without the one for RELRO, and leaves the old numbers.

- **A new load address for a section of a linked file**\
  It moves only with its whole segment, and by a multiple of the alignment of the segment. GNU objcopy divides the segment, or writes a file that may not load.

## Related

[strip(1)](strip.md), [readelf(1)](readelf.md), [elfedit(1)](elfedit.md)

[Manual page](../../userland/man/pages/man1/objcopy.1) · [All commands](README.md)
