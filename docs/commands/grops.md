<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/grops.1. Do not edit it by hand. -->

# grops

Turn the output of troff into PostScript.

Compared with **GNU groff 1.23.0**, the version in Debian 13, in 1 of its [10 test cases](../../userland/grops/suite).

> [!NOTE]
> **Limits:** The document names its fonts, which every printer and viewer for PostScript has, and holds none. The procedures in it are of this program's own, so a PROLOGUE of the original's does not work with it.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [What a document can say](#what-a-document-can-say) · [Exit status](#exit-status) · [Environment](#environment) · [Related](#related)

## Examples

```sh
groff -Tps -P-pa4 -P-l -t table.roff >table.ps
```

## Usage

```
grops [-glm] [-b FLAGS] [-c COPIES] [-I FOLDER] [-p PAPER] [-P PROLOGUE] [-w THICKNESS]
      [FILE...]
```

Read the output of troff `-Tps` from each FILE, or from standard input, and write a document in PostScript to standard output. [groff(1)](groff.md) does this by itself. Options for this program go through its `-P`.

## Options

- **`-b FLAGS`**\
  Work around readers that take less than the standard allows. FLAGS is a sum of these numbers: 1 to write no comments about the document's setup, 2 and 4 to leave comments out of included files, 8 to say that the file has version 2.0 of the conventions for the structure of documents, and 16 to name no size of paper.

- **`-c COPIES`**\
  Print this many copies of each page.

- **`-g`**\
  Let the printer say how long its paper is.

- **`-I FOLDER`**\
  Look for included files in FOLDER before the current one. This option can be repeated.

- **`-l`**\
  Turn the pages on their sides.

- **`-m`**\
  Feed the paper by hand.

- **`-p PAPER`**\
  Use this paper: letter, legal, tabloid, ledger, statement, executive, a0 to a7, b0 to b7, c0 to c7, d0 to d7, com10, monarch, dl, the first line of a file that names one of them, or a height and a width with their units, such as 11i,8.5i. The usual one is that of `/etc/papersize`, or else letter.

- **`-P PROLOGUE`**\
  Use the procedures in the file PROLOGUE instead of those of this program.

- **`-w THICKNESS`**\
  Draw lines this many thousandths of an em thick. The usual number is 40.

- **`--help`**\
  Show the help and exit.

- **`-v`**, **`--version`**\
  Show the version and exit.

## What a document can say

A document can give commands to this driver with \\X'ps: ...':

- **`ps: exec CODE`**\
  Run CODE, which is PostScript, at this place.

- **`ps: def CODE`**\
  Put CODE before the first page, where it can define procedures.

- **`ps: mdef N CODE`**\
  The same, for CODE that has N definitions.

- **`ps: import FILE X1 Y1 X2 Y2 WIDTH [HEIGHT]`**\
  Put the picture in FILE here, whose corners are the four numbers, WIDTH units wide.

- **`ps: file NAME`**\
  Copy a file of PostScript to this place.

- **`ps: invis`**, **`ps: endinvis`**\
  Leave out what is between them.

The macro .PSPIC of a document for ps puts a picture in the text: .PSPIC `[-L|-R|-C|-I` *INDENT*] *FILE* \[*WIDTH* \[*HEIGHT*]].

## Exit status

0 on success, 1 after a usage error, and 3 when the input is no output of troff, or is for another device.

## Environment

PAPERCONF, `SOURCE_DATE_EPOCH`, and TZ mean what [groff(1)](groff.md) says.

## Related

[groff(1)](groff.md), [gropdf(1)](gropdf.md), [troff(1)](troff.md)

[Manual page](../../userland/man/pages/man1/grops.1) · [All commands](README.md)
