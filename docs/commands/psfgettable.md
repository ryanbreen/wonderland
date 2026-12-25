<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/psfgettable.1. Do not edit it by hand. -->

# psfgettable

Write out a console font's Unicode table.

Compared with **kbd 2.7.1**, the version in Debian 13, in all of its [15 test cases](../../userland/psfgettable/suite).

## Usage

```
psfgettable infont [outtable]
```

psfgettable writes the Unicode table of the console font *infont* to *outtable*, or to standard output, as text: a line for each glyph, with its number and the characters it shows. [psfaddtable(1)](psfaddtable.md) reads this text back, and describes it.

*infont* may be `-`, standard input, and *outtable* may be `-`, standard output. A font that has no table gives a line without characters for each glyph.

## Options

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

These count only as the one argument. Any other name that starts with `-` is a file.

## Exit status

0 on success, 64 for a usage error, 65 when an input file is not a font, 66 when an input file cannot be opened, 73 when an output file cannot be opened, and 74 when it cannot be written.

## Notes

Both forms of PC Screen Font are read, the first (256 or 512 glyphs, 8 pixels wide) and the second (any number, any width), and a font is written in the form it was read in. A font without either form's header is refused.

Every file is opened before any is read, so an output file is emptied even when the font turns out to be bad. An output file that is also an input file under any name is refused, with status 73, and nothing is changed.

## Related

[psfaddtable(1)](psfaddtable.md), [psfstriptable(1)](psfstriptable.md), [psfxtable(1)](psfxtable.md), [setfont(8)](setfont.md)

[Manual page](../../userland/man/pages/man1/psfgettable.1) · [All commands](README.md)
