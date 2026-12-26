<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/strings.1. Do not edit it by hand. -->

# strings

Print the printable runs of characters in files.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in 25 of its [26 test cases](../../userland/strings/suite).

> [!NOTE]
> **Limits:** `-d` knows 64-bit little-endian ELF files. A 32-bit or big-endian ELF file is an error, and each section of a file of another format, such as PE, is not looked up: all of the file is searched.

## Examples

List the text of at least 8 characters in a file, with its place.

```sh
strings -n 8 -t x data
```

List the names that a program for Windows holds in 16-bit characters.

```sh
strings -e l setup.exe
```

## Usage

```
strings [OPTION]... [FILE]...
```

Print each run of at least 4 printable ASCII characters or tabs in each FILE, on a line of its own. Without FILE, search standard input.

## Options

- **`-a`**, **`-`**, **`--all`**\
  Search all of each file. This is the default. A lone `-` is not a file.

- **`-d`**, **`--data`**\
  Search only the sections of an ELF object or program that are loaded when it runs. Any other file is searched from start to end.

- **`-n`**, **`--bytes COUNT`**, **`-COUNT`**\
  Print runs of at least COUNT characters. After `-n`, COUNT can also be octal after 0, or hexadecimal after 0x. `-COUNT` is chosen over `-n`.

- **`-w`**, **`--include-all-whitespace`**\
  Let newlines and the other space characters be part of a run.

- **`-e`**, **`--encoding CODE`**\
  Choose what a character is: s for 7 bits, S for 8 bits, b or l for 16 bits, or B or L for 32 bits. With b and B the high byte is first, and with l and L it is last.

- **`-U`**, **`--unicode HOW`**\
  Let characters of UTF-8 be part of a run too, whatever `-e` says, and print them according to HOW. locale, or l, prints them as they are. hex, or x, prints their bytes, as \<0xc3a9>. escape, or e, prints their numbers, as \\u00e9. highlight, or h, does so too, in red on a terminal. default, or d, and invalid, or i, let a run end there. With invalid, characters have 7 bits, whatever `-e` says.

- **`-T`**, **`--target NAME`**\
  With `-d`, say what format the files have, such as elf64-little. ELF files are recognized without it. If NAME is not a known format, search all of each file.

- **`-t`**, **`--radix RADIX`**\
  Before each run, print its place in the file, in base 8 for o, 10 for d, or 16 for x.

- **`-o`**\
  The same as `-t` o.

- **`-f`**, **`--print-file-name`**\
  Before each run, print the name of its file.

- **`-s`**, **`--output-separator TEXT`**\
  End each run with TEXT, and not with a newline.

- **`@FILE`**\
  Read arguments from FILE, and use them in this one's place. Spaces or newlines are between them, and quotation marks or a backslash make those part of one. If there is no such FILE, this is the name of a file to search.

## Notes

With `-U` locale, GNU strings 2.44 prints only the first byte of each character that is not ASCII. With `-U` escape, it gets the numbers above U+FFFF wrong, and with `-U` it takes bytes for characters that UTF-8 never holds. This one does none of that.

## Related

[od(1)](od.md), [hexdump(1)](hexdump.md)

[Manual page](../../userland/man/pages/man1/strings.1) · [All commands](README.md)
