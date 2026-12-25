<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/psfxtable.1. Do not edit it by hand. -->

# psfxtable

Add, read out, or remove a console font's Unicode table.

Compared with **kbd 2.7.1**, the version in Debian 13, in all of its [19 test cases](../../userland/psfxtable/suite).

## Usage

```
psfxtable [-i infont] [-o outfont] [-it intable] [-ot outtable] [-nt]
```

psfxtable reads the console font *infont* and writes the font, its Unicode table, or both. [psfaddtable(1)](psfaddtable.md), [psfgettable(1)](psfgettable.md), and [psfstriptable(1)](psfstriptable.md) do its common jobs.

A file named `-` is standard input or standard output.

## Options

The options are whole words, and cannot be shortened or joined. When one is given twice, the last counts.

- **`-i`**, **`-if infont`**\
  Read this font. The default is standard input.

- **`-o`**, **`-of outfont`**\
  Write the font to this file. A font that has no table, and is given none, is written with an empty one.

- **`-it intable`**\
  Give the font the table in this text file, which [psfaddtable(1)](psfaddtable.md) describes. The font's own table is not read then, so `-it` cannot be used with `-ot`.

- **`-ot outtable`**\
  Write the table of *infont* to this file, as text.

- **`-nt`**\
  Write the font without a table, even when `-it` is given.

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

`-h`, `--help`, `-V`, and `--version` count only as the one argument.

## Exit status

0 on success, 64 for a usage error, 65 when an input file is not a font, a line of the table cannot be used, or `-it` and `-ot` are both given, 66 when an input file cannot be opened, 73 when an output file cannot be opened, and 74 when it cannot be written.

## Notes

Both forms of PC Screen Font are read, the first (256 or 512 glyphs, 8 pixels wide) and the second (any number, any width), and a font is written in the form it was read in. A font without either form's header is refused.

Every file is opened before any is read, so an output file is emptied even when the font turns out to be bad. An output file that is also an input file or the other output file, under any name is refused, with status 73, and nothing is changed.

## Related

[psfaddtable(1)](psfaddtable.md), [psfgettable(1)](psfgettable.md), [psfstriptable(1)](psfstriptable.md), [setfont(8)](setfont.md)

[Manual page](../../userland/man/pages/man1/psfxtable.1) · [All commands](README.md)
