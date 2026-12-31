<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/groff.1. Do not edit it by hand. -->

# groff

Format documents for a printer, a terminal, or a browser.

Compared with **GNU groff 1.23.0**, the version in Debian 13, in 78 of its [95 test cases](../../userland/groff/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Limits](#limits) · [Options that prepare the text](#options-that-prepare-the-text) · [Options for the text](#options-for-the-text) · [Options for the output](#options-for-the-output) · [Other options](#other-options) · [Language](#language) · [Exit status](#exit-status) · [Environment](#environment) · [Related](#related)

## Examples

A manual page as a PDF.

```sh
groff -Tpdf -man draft.1 >draft.pdf
```

A page of the web, from a text with tables and equations, in UTF-8.

```sh
groff -Thtml -k -t -e notes.roff >notes.html
```

Print on A4.

```sh
groff -l -P-pa4 letter.roff
```

## Usage

```
groff [-abcCeEgGijklNpRsStUVXzZ] [OPTION...] [FILE...]
groff -T DEVICE -man [FILE...]
```

Format each FILE, or standard input, which is written in the roff(7) language, and write a document for DEVICE. A FILE of `-` is standard input. The usual device is ps, for PostScript.

groff stands for a row of programs, each of which is a command too. The preprocessors come first, when an option asks for them: [preconv(1)](preconv.md), [soelim(1)](soelim.md), [pic(1)](pic.md), [tbl(1)](tbl.md), and [eqn(1)](eqn.md), in this order. [troff(1)](troff.md) sets the text. The driver of the device then writes the document: [grops(1)](grops.md), [gropdf(1)](gropdf.md), [post-grohtml(1)](post-grohtml.md), or [grotty(1)](grotty.md). Here all of them run in one program, and nothing has to be in PATH.

## Limits

The packages ms, me, mm, and mom are not here. Their files work when a folder of `-M` has them.

The devices are those above. There are none for TeX's dvi, for particular printers of Canon and HP, or for the X Window System, and no other fonts can be added. A preprocessor for bibliographies, refer, is not here either.

A character of East Asia is two columns wide on a terminal, and here the text after it begins there. The original counts one column.

Without `-U`, a mark that lets a viewer of pdf run a program or open a file is left out with a warning.

Line and page breaks come out where the original has them, for the same measures of the same fonts. What these requests ask for is left out: `.backtrace`, `.brnl`, `.brpnl`, `.cp`, `.hpf`, `.hpfa`, `.hpfcode`, `.pev`, `.pm`, `.pnr`, `.ptr`, `.spreadwarn`, `.troff`, and `.warnscale`.

## Options that prepare the text

- **`-e`**\
  Set the equations between .EQ and .EN, as [eqn(1)](eqn.md) does.

- **`-k`**\
  Read UTF-8, or the encoding that a file declares, as [preconv(1)](preconv.md) does. Without this option and the next two, input is ISO-8859-1.

- **`-D ENCODING`**\
  Like `-k`, with ENCODING for a file that does not say what it is.

- **`-K ENCODING`**\
  Like `-k`, with ENCODING for every file.

- **`-N`**\
  Let no equation between delimiters go past the end of its line, as `-N` of eqn.

- **`-p`**\
  Draw the pictures between .PS and .PE, as [pic(1)](pic.md) does.

- **`-s`**\
  Read the files that `.so` names first, as [soelim(1)](soelim.md) does, so that they are prepared too.

- **`-t`**\
  Lay out the tables between .TS and .TE, as [tbl(1)](tbl.md) does.

- **`-R`**, **`-g`**, **`-G`**, **`-j`**\
  Run refer, grn, grap, or chem on the text. These are programs of their own, which have to be in PATH.

## Options for the text

- **`-a`**\
  Write the text of the pages without their layout.

- **`-b`**, **`-C`**\
  Accepted for compatibility. A `-C` also goes to the preprocessors.

- **`-c`**\
  Use no colors.

- **`-d NAME=TEXT`**\
  Define a string. Without =, the name is the first letter.

- **`-E`**\
  Give no messages of the formatter.

- **`-f FAMILY`**\
  Set the text in this family of fonts. The families are A (Avant Garde), BM (Bookman), C (Courier), H (Helvetica), HN (Helvetica Narrow), N (New Century Schoolbook), P (Palatino), and T (Times), which is the usual one.

- **`-I FOLDER`**\
  Look for files that a document names in FOLDER before the current one, unless their names begin with a slash. This option can be repeated.

- **`-i`**\
  Read standard input after the files.

- **`-m PACKAGE`**\
  Load a package of macros. The packages man, mdoc, and mandoc, which are for manual pages, are built in, as are cs, de, den, en, fr, it, ja, sv, and zh, for the rules of a language. Any other one is a file PACKAGE.tmac or tmac.PACKAGE in a FOLDER of `-M` or of `GROFF_TMAC_PATH`.

- **`-M FOLDER`**\
  Look for packages in FOLDER. This option can be repeated.

- **`-n NUMBER`**\
  Number the first page NUMBER.

- **`-o LIST`**\
  Print only these pages, such as 1,4-6,9-.

- **`-r NAME=NUMBER`**\
  Set a register. Without =, the name is the first letter. [nroff(1)](nroff.md) names those of manual pages.

- **`-S`**\
  Let the document run no commands and write no files. That is the usual way. Of `-S` and `-U`, the last one counts, and those of `GROFF_OPTIONS` come before those of the command line.

- **`-U`**\
  Allow a document to run commands and write files. Use it only for a document that you trust.

- **`-w KIND`**, **`-W KIND`**\
  Give warnings of a kind, or none of it. [nroff(1)](nroff.md) names the kinds.

## Options for the output

- **`-T DEVICE`**\
  Write for this device:

  - **`ps`**\
    PostScript, for printers

  - **`pdf`**\
    PDF

  - **`html`**, **`xhtml`**\
    a page of the web

  - **`utf8`**, **`latin1`**, **`ascii`**\
    text for a terminal

- **`-l`**\
  Send the document to the printer with lpr.

- **`-L ARGUMENT`**\
  Give ARGUMENT to lpr. This option can be repeated.

- **`-P ARGUMENT`**\
  Give ARGUMENT to the driver of the device, as in `-P-pa4` for paper of the size A4 or `-P-l` for wide pages. This option can be repeated.

- **`-V`**\
  Write the commands that would do the same, and run nothing.

- **`-X`**\
  Show the document in a window with gxditview, which has to be in PATH.

- **`-z`**\
  Print only the diagnostics.

- **`-Z`**\
  Write what the driver would read, which groff\_out(5) describes, and run no driver.

## Other options

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-v`**, **`--version`**\
  Show the version and exit.

`-F` *FOLDER* is accepted and has no effect: the measures of the fonts are built in.

## Language

All that [nroff(1)](nroff.md) says of the language is true here as well. For ps, pdf, and html there are more characters, sizes of type, kerning, ligatures, colors, and drawings. The fonts are the 35 that PostScript printers have, by their names in groff, such as TR, HB, CW, and S, and `.fp` and `.ftr` give them others. Such a printer or viewer has the fonts itself, so no document holds them.

For pdf there are the macros that [gropdf(1)](gropdf.md) describes, for bookmarks, links, and the properties of the document. For html there are those of groff\_www(7) that set a link, a picture, a line, a list, or the title.

## Exit status

0 on success, 1 when a file could not be read or formatted, when a picture had a mistake and was left out, or after a usage error, and 3 when the device is not known or its driver could not go on. Warnings do not change the status.

## Environment

- **`GROFF_OPTIONS`**\
  Options to use before those of the command.

- **`GROFF_TMAC_PATH`**\
  Folders of packages, separated by colons, after those of `-M`.

- **`GROFF_TYPESETTER`**\
  The device when there is no `-T`.

- **`PAPERCONF`**\
  A file that names the paper, instead of `/etc/papersize`.

- **`SOURCE_DATE_EPOCH`**\
  The date for the document, in seconds since 1970, instead of the present. It is told in UTC.

- **`TZ`**\
  The time zone of the present.

## Related

[eqn(1)](eqn.md), [gropdf(1)](gropdf.md), [grops(1)](grops.md), [grotty(1)](grotty.md), [man(1)](man.md), [nroff(1)](nroff.md), [pic(1)](pic.md), [post-grohtml(1)](post-grohtml.md), [preconv(1)](preconv.md), [soelim(1)](soelim.md), [tbl(1)](tbl.md), [troff(1)](troff.md)

[Manual page](../../userland/man/pages/man1/groff.1) · [All commands](README.md)
