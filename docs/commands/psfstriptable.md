<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/psfstriptable.1. Do not edit it by hand. -->

# psfstriptable

Remove a console font's Unicode table.

Compared with **kbd 2.7.1**, the version in Debian 13, in all of its [11 test cases](../../userland/psfstriptable/suite).

## Usage

```
psfstriptable infont outfont
```

psfstriptable writes the console font *infont* to *outfont* without its Unicode table. A font that has none is written as it is.

*infont* may be `-`, standard input, and *outfont* may be `-`, standard output.

## Options

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

## Exit status

0 on success, 64 for a usage error, 65 when an input file is not a font, 66 when an input file cannot be opened, 73 when an output file cannot be opened, and 74 when it cannot be written.

## Notes

Both forms of PC Screen Font are read, the first (256 or 512 glyphs, 8 pixels wide) and the second (any number, any width), and a font is written in the form it was read in. A font without either form's header is refused.

Every file is opened before any is read, so an output file is emptied even when the font turns out to be bad. An output file that is also an input file under any name is refused, with status 73, and nothing is changed.

## Related

[psfaddtable(1)](psfaddtable.md), [psfgettable(1)](psfgettable.md), [psfxtable(1)](psfxtable.md), [setfont(8)](setfont.md)

[Manual page](../../userland/man/pages/man1/psfstriptable.1) · [All commands](README.md)
