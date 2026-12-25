<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/psfaddtable.1. Do not edit it by hand. -->

# psfaddtable

Add a Unicode table to a console font.

Compared with **kbd 2.7.1**, the version in Debian 13, in all of its [13 test cases](../../userland/psfaddtable/suite).

## Usage

```
psfaddtable infont intable outfont
```

psfaddtable writes the console font *infont* to *outfont* with the Unicode table that the text file *intable* describes, which says what characters each glyph of the font shows. A table that *infont* already has is replaced.

*infont* and *intable* may be `-`, standard input, and *outfont* may be `-`, standard output.

## Options

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

## Table file format

Each line starts with the number of a glyph, from 0, in decimal, octal with a leading 0, or hexadecimal with 0x. The characters the glyph shows follow it, each written U+ and four hexadecimal digits, separated by blanks. A sequence of characters that the glyph shows together is written with commas:

```
    # An A, an A with an acute accent, and a B.
    0x41  U+0041
    0x42  U+00c1 U+0041,U+0301
    0x43  U+0042
```

A line may name a range of glyphs instead, followed by a range of as many characters, or by `idem` when each glyph shows the character of its own number:

```
    0x20-0x7e  idem
    0x80-0x83  U+2580-U+2583
```

A # starts a comment, and empty lines are skipped. A glyph may have several lines, whose characters add up, and one that no line names has none. The rest of a line that psfaddtable does not understand is reported and ignored. The last line must end with a newline.

## Exit status

0 on success, 64 for a usage error, 65 when an input file is not a font or a line of the table cannot be used, 66 when an input file cannot be opened, 73 when an output file cannot be opened, and 74 when it cannot be written.

## Notes

Both forms of PC Screen Font are read, the first (256 or 512 glyphs, 8 pixels wide) and the second (any number, any width), and a font is written in the form it was read in. A font without either form's header is refused.

Every file is opened before any is read, so an output file is emptied even when the font turns out to be bad. An output file that is also an input file under any name is refused, with status 73, and nothing is changed.

A glyph's single characters are written before its sequences, whatever their order in *intable*, because the format cannot tell a character after a sequence from one more character of it. kbd's psfaddtable keeps their order, and such a character is then read back as part of the sequence.

## Related

[psfgettable(1)](psfgettable.md), [psfstriptable(1)](psfstriptable.md), [psfxtable(1)](psfxtable.md), [setfont(8)](setfont.md)

[Manual page](../../userland/man/pages/man1/psfaddtable.1) · [All commands](README.md)
