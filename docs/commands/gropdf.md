<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/gropdf.1. Do not edit it by hand. -->

# gropdf

Turn the output of troff into a PDF.

Compared with **GNU groff 1.23.0**, by the images and the text of its pages, but not in its suite, which has [7 test cases](../../userland/gropdf/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Macros for pdf](#macros-for-pdf) · [Exit status](#exit-status) · [Environment](#environment) · [Related](#related)

## Examples

```sh
groff -Tpdf -P-pa4 -man draft.1 >draft.pdf
```

## Usage

```
gropdf [-dels] [-I FOLDER] [-p PAPER] [-u[MAP]] [FILE...]
```

Read the output of troff `-Tpdf` from each FILE, or from standard input, and write a PDF to standard output. [groff(1)](groff.md) does this by itself. Options for this program go through its `-P`.

## Options

- **`-d`**\
  Leave the PDF uncompressed, so that it can be read.

- **`-I FOLDER`**\
  Look for pictures in FOLDER before the current one. This option can be repeated.

- **`-l`**\
  Make the pages wider than high.

- **`-p PAPER`**\
  Use this paper, by a name or a height and a width, as [grops(1)](grops.md) does.

- **`-s`**\
  Say in a comment at the end how many pages there are.

- **`-u[MAP]`**\
  Take the characters that the glyphs stand for from the CMap in the file MAP, or say nothing about them without MAP. They are for those who copy or search the text.

- **`--help`**\
  Show the help and exit.

- **`-v`**, **`--version`**\
  Show the version and exit.

`-e`, `-F` *FOLDER*, and `-y` *FOUNDRY* are accepted and have no effect.

## Limits

The PDF names its fonts and does not hold them. Every viewer has the 14 that PDF itself names: those of Times, Helvetica, and Courier, the symbols, and the dingbats. For another one, such as Palatino, a viewer without it takes one that is like it.

A mark that lets a viewer run a program or a script, or open a file, is left out with a warning. For a document that you trust, groff `-U` keeps it. This program alone never does.

`.pdfhref` does not know the options `-X` and `-F`, and there are no tags or maps of references for other documents. A title in the outline keeps its letters as they are.

## Macros for pdf

With `-Tpdf`, a document has these macros:

- **`.pdfbookmark [-T TAG] LEVEL TITLE`**\
  Add TITLE to the outline, at LEVEL, for this place.

- **`.pdfhref L [-D PLACE] [-F FILE] [-P BEFORE] [-A AFTER] TEXT`**\
  Set TEXT as a link to PLACE in the document, or in the PDF with the name FILE.

- **`.pdfhref M [-N] PLACE`**\
  Give this place a name.

- **`.pdfhref W [-D ADDRESS] TEXT`**\
  Set TEXT as a link to an address of the web.

- **`.pdfinfo /KEY VALUE`**\
  Say something of the document, such as its /Title or /Author.

- **`.pdfview WORDS`**\
  Say how a viewer opens the document, as in /PageMode /FullScreen.

- **`.pdfnote [-T TITLE] TEXT`**\
  Leave a note in the page.

- **`.PDFPIC [-L|-C|-R|-I INDENT] FILE [WIDTH [HEIGHT]]`**\
  Put the first page of the PDF in FILE in the text.

- **`.pdfpagename NAME`**\
  Name this page.

- **`.pdfswitchtopage before|after|top|bottom [NAME]`**\
  Put the pages from here on in another place of the document.

- **`.pdfbackground page|fill|box ...`**\
  Color the pages, or draw a box behind the text.

- **`.pdftransition ...`**, **`.pdfpause`**\
  Say how the viewer goes to the next page, and where a presentation stops.

- **`.pdfmarksuspend`**, **`.pdfmarkrestart`**\
  Let a link stop at the end of a column, and go on at the top of the next one.

## Exit status

0 on success, 1 after a usage error, and 3 when the input is no output of troff.

## Environment

- **`GROPDF_NOSLIDE`**\
  When set, make one page of each page, whatever `.pdfpause` says.

PAPERCONF and `SOURCE_DATE_EPOCH` mean what [groff(1)](groff.md) says.

## Related

[groff(1)](groff.md), [grops(1)](grops.md), [troff(1)](troff.md)

[Manual page](../../userland/man/pages/man1/gropdf.1) · [All commands](README.md)
