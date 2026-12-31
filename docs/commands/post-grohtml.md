<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/post-grohtml.1. Do not edit it by hand. -->

# post-grohtml

Turn the output of troff into a page of the web.

Compared with **GNU groff 1.23.0**, by what its pages say, but not in its suite, which has [8 test cases](../../userland/post-grohtml/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [What becomes of a document](#what-becomes-of-a-document) · [Exit status](#exit-status) · [Environment](#environment) · [Related](#related)

## Examples

```sh
groff -Thtml -P-l -man draft.1 >draft.html
```

## Usage

```
post-grohtml [-bCGhlnrVy] [-F FOLDER] [-j STEM] [-s SIZE] [-S LEVEL] [-x DIALECT]
             [FILE...]
```

Read the output of troff `-Thtml` from each FILE, or from standard input, and write a page of the web in UTF-8. [groff(1)](groff.md) does this by itself. Options for this program go through its `-P`.

## Options

- **`-b`**\
  Give the page a white background.

- **`-C`**\
  Do not write when the page was made.

- **`-G`**\
  Do not write what made the page.

- **`-h`**\
  Make headings of bold text in a larger size, not of the marks for headings.

- **`-j STEM`**\
  Write each section to a file of its own, STEM-1.html, STEM-2.html, and so on, with links between them, and the first part to standard output.

- **`-l`**\
  Do not list the headings at the top.

- **`-n`**\
  Name the places of headings by their numbers, not by their words.

- **`-r`**\
  Draw no lines above and below the page.

- **`-s SIZE`**\
  Take text of SIZE points as that of the browser. The usual size is 10.

- **`-S LEVEL`**\
  With `-j`, begin a file at headings of LEVEL too. The usual level is 1.

- **`-V`**\
  Link to a service that checks the page.

- **`-x DIALECT`**\
  Write HTML for 4, or XHTML for x.

- **`-y`**\
  With `-V`, say what made the page.

- **`--help`**\
  Show the help and exit.

- **`-v`**, **`--version`**\
  Show the version and exit.

`-F` *FOLDER* is accepted and has no effect, as the fonts are the browser's.

## Limits

This program works with the output of [troff(1)](troff.md) here, which says in it where paragraphs and tables begin. The program pre-grohtml, which the original needs before it, does not exist here, as nothing is left for it to do.

A drawing outside of a picture for [pic(1)](pic.md) is left out with a warning, but a line across the page becomes a rule.

A link to an address of javascript, vbscript, or data becomes text without a link.

## What becomes of a document

Paragraphs, headings, lists, tables, and text in lines that are not filled become the marks that HTML has for them. Equations become MathML, and pictures of [pic(1)](pic.md) become SVG inside of the page, so there are no other files. A picture that .PSPIC or groff\_www(7)'s .IMG names is a link to its file.

## Exit status

0 on success, 1 after a usage error, and 3 when the input is no output of troff.

## Environment

`SOURCE_DATE_EPOCH` and TZ mean what [groff(1)](groff.md) says.

## Related

[eqn(1)](eqn.md), [groff(1)](groff.md), [pic(1)](pic.md), [troff(1)](troff.md)

[Manual page](../../userland/man/pages/man1/post-grohtml.1) · [All commands](README.md)
