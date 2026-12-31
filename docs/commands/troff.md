<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/troff.1. Do not edit it by hand. -->

# troff

Format documents for the driver of a device.

Compared with **GNU groff 1.23.0**, the version in Debian 13, in 29 of its [33 test cases](../../userland/troff/suite).

> [!NOTE]
> **Limits:** Those of [groff(1)](groff.md). Only for html does the output say where the headings of a manual page are.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Output](#output) · [Exit status](#exit-status) · [Environment](#environment) · [Related](#related)

## Examples

What the driver for a terminal gets.

```sh
echo 'Hello, \fBworld\fP.' | troff -Tutf8
```

The same document in two steps.

```sh
troff -Tps -man draft.1 | grops >draft.ps
```

## Usage

```
troff [-abcCEiRSUz] [-d NAME=TEXT] [-f FAMILY] [-I FOLDER] [-m PACKAGE] [-M FOLDER]
      [-n NUMBER] [-o LIST] [-r NAME=NUMBER] [-T DEVICE] [-w KIND] [-W KIND]
      [FILE...]
```

Format each FILE, or standard input, which is written in the roff(7) language, and write what the driver of DEVICE reads: [grops(1)](grops.md), [gropdf(1)](gropdf.md), [post-grohtml(1)](post-grohtml.md), or [grotty(1)](grotty.md). A FILE of `-` is standard input.

[groff(1)](groff.md) is the usual way to run this program. It prepares the text and calls the driver.

## Options

- **`-a`**\
  Write the text of the pages without their layout, and nothing for a driver.

- **`-T DEVICE`**\
  Format for ps, pdf, html, xhtml, utf8, latin1, or ascii. The usual one is ps.

The other options are those of [groff(1)](groff.md): `-c` for no colors, `-d` and `-r` for a string and a register, `-E` for no messages, `-f` for a family of fonts, `-i` to read standard input last, `-I` and `-M` for the folders of files and of packages, `-m` for a package, `-n` and `-o` for the numbers of pages, `-U` to allow a document to run commands and write files, `-w` and `-W` for warnings, and `-z` for no output. The options `-b`, `-C`, `-F` *FOLDER*, `-R`, and `-S` are accepted and have no effect.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-v`**, **`--version`**\
  Show the version and exit.

## Output

Each line of the output is a command that groff\_out(5) describes, such as f5 for the font in the fifth place, s10000 for its size, H72000 and V120000 for a place, and tword for a word. Measures are in units of the device, of which the third line says how many an inch has.

## Exit status

0 on success, and 1 when a file could not be read or formatted, or after a usage error.

## Environment

`GROFF_TMAC_PATH`, `GROFF_TYPESETTER`, PAPERCONF, `SOURCE_DATE_EPOCH`, and TZ mean what [groff(1)](groff.md) says.

## Related

[groff(1)](groff.md), [gropdf(1)](gropdf.md), [grops(1)](grops.md), [grotty(1)](grotty.md), [nroff(1)](nroff.md), [post-grohtml(1)](post-grohtml.md)

[Manual page](../../userland/man/pages/man1/troff.1) · [All commands](README.md)
