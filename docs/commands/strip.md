<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/strip.1. Do not edit it by hand. -->

# strip

Remove symbolic or debugging information from ELF files.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in all of its [29 test cases](../../userland/strip/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Take the symbols out of a program, into a second file.

```sh
strip -o app.small app
```

## Usage

```
strip [OPTION ...] FILE ...
```

Without options, remove the static symbol table and debugging sections. The dynamic symbol table remains available to the loader. For a regular archive, edit each object in order and rebuild the symbol index from the retained definitions. A member that is not an object is reported and copied as it is. Any other member error prevents publication. The command stages each result beside its destination and installs it by rename, so a failure leaves the input as it was. A file with several hard links is written in place, and so is one whose owner or attributes a new file cannot get. If that fails, the message names the staged file, which stays. An operand `@FILE` is replaced with the words in FILE.

## Options

- **`-s`**, **`--strip-all`**\
  Discard static symbols, relocations that use them, and debugging data.

- **`-g`**, **`-S`**, **`-d`**, **`--strip-debug`**\
  Remove debugging sections and file symbols.

- **`--strip-unneeded`**\
  Also remove symbols no longer needed for linking.

- **`-K NAME`**, **`-N NAME`**\
  Retain or delete a named symbol. Add `-w` for wildcard matching, where an initial exclamation mark excludes the names that match. It is an error to delete a symbol that a relocation uses.

- **`-x`**, **`-X`**\
  Discard local symbols with `-x` or compiler temporaries with `-X`.

- **`--keep-file-symbols`**, **`--keep-section-symbols`**\
  Retain the symbols that name source files or sections.

- **`-R PATTERN`**, **`--keep-section=PATTERN`**\
  Remove or keep matching sections. Quote patterns to protect them from the shell. An initial exclamation mark cancels an earlier match.

- **`--remove-relocations=PATTERN`**\
  Remove the relocations of matching sections.

- **`--strip-section-headers`**\
  Leave out the section headers. A linked file can still run.

- **`--only-keep-debug`**\
  Produce a debugging companion with section addresses but no program text.

- **`--strip-dwo`**\
  Remove the sections whose names end in `.dwo`.

- **`--no-merge-notes`**\
  Leave build notes alone, as this command always does.

- **`-o OUTPUT`**\
  Use a separate destination for a single input.

- **`-p`**\
  Copy access and modification times from the input.

- **`-D`**, **`-U`**\
  Write archives without dates, owners, and modes (the default), or keep them.

- **`-F FORMAT`**, **`-I FORMAT`**, **`-O FORMAT`**\
  Name the format of both files, of the input, or of the output: an ELF format such as elf64-littleaarch64, elf32-i386, or elf32-littlearm, or binary, which takes the file as bytes, even an archive. The last option that names a side decides. `--info` lists the names. A linked file with dynamic tables keeps its class and its machine.

- **`-v`**, **`--verbose`**\
  Name each file as it is written.

- **`--info`**\
  List the formats, and exit.

## Limits

This command edits ELF files only. The result must fit in memory. Thin archive editing, plugin loading, and note coalescing (`-M`) are unavailable. What follows the end of the ELF file, such as the signature of a kernel module, is dropped, as the original does. On macOS, a new file does not get the access control list of the old one.

## Related

[objcopy(1)](objcopy.md), [readelf(1)](readelf.md)

[Manual page](../../userland/man/pages/man1/strip.1) · [All commands](README.md)
