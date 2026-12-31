<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/elfedit.1. Do not edit it by hand. -->

# elfedit

Change ELF identification fields.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in all of its [9 test cases](../../userland/elfedit/suite).

> [!NOTE]
> **Limits:** Header fields can be edited in individual little-endian ELF32 and ELF64 files. Archives are unsupported. When `--output-mach` names the machine that the file already has, the reference leaves out the other changes without a word. They are made here.

## Usage

```
elfedit [INPUT-FILTER ...] OUTPUT-OPTION ... FILE ...
```

Check the selected input fields before changing any bytes in a file. Each edit replaces the named file by rename. A file with several hard links is written in place, and so is one whose owner or attributes a new file cannot get. If that fails, the message names the staged file, which stays. Changing a header never translates the instructions.

## Options

- **`--output-type=TYPE`**\
  Set the object type to none, rel, exec, or dyn.

- **`--output-mach=MACHINE`**\
  Choose none, i386, IAMCU, L1OM, K1OM, or x86-64. A file whose class does not fit the machine is refused: i386 and IAMCU need a 32-bit file, and L1OM and K1OM a 64-bit one. The class is not a field that elfedit changes.

- **`--output-osabi=ABI`**\
  Set the operating system convention. Examples include none, GNU, and FreeBSD. Linux is another spelling of GNU.

- **`--output-abiversion=N`**\
  Write the ABI version byte. N must be between 0 and 255.

- **`--input-type`**, **`--input-mach`**, **`--input-osabi`**, **`--input-abiversion`**\
  Require the specified original value. These options take the same values as their output counterparts.

- **`--enable-x86-feature=FEATURE`**, **`--disable-x86-feature=FEATURE`**\
  Set or clear ibt, shstk, `lam_u48`, or `lam_u57` in an existing GNU property note in an x86-64 executable or shared object.

## Related

[readelf(1)](readelf.md), [objcopy(1)](objcopy.md)

[Manual page](../../userland/man/pages/man1/elfedit.1) · [All commands](README.md)
