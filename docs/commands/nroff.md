<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/nroff.1. Do not edit it by hand. -->

# nroff

Format documents for a terminal.

Compared with **GNU groff 1.23.0**, the version in Debian 13, in all of its [135 test cases](../../userland/nroff/suite).

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Language](#language) · [Exit status](#exit-status) · [Environment](#environment) · [Related](#related)

## Examples

Read a page of a manual that is not installed.

```sh
nroff -man foo.1 | less -R
```

Set it in lines of 60 characters.

```sh
nroff -man -rLL=60n foo.1
```

Set the tables in it too.

```sh
nroff -t -mandoc foo.1
```

## Usage

```
nroff [-bcehikpqstzCERSUV] [OPTION...] [FILE...]
nroff -man [FILE...]
```

Format each FILE, or standard input, which is written in the roff(7) language, and write the text for a terminal. A FILE of `-` is standard input. Output is in pages of 66 lines, except that manual pages are one long page.

## Options

- **`-c`**\
  Show bold and underlined text by overstriking, for [less(1)](less.md) and for printers. The default is terminal control sequences.

- **`-d NAME=TEXT`**\
  Define a string. Without =, the name is the first letter.

- **`-h`**\
  Use tabs for wide spaces.

- **`-i`**\
  Read standard input after the files.

- **`-k`**\
  Find out each file's character set: the one its first line declares, or its second after another comment, or UTF-8, or else ISO-8859-1. Without `-k` and `-K`, input is ISO-8859-1.

- **`-K CODE`**\
  Like `-k`, with CODE for a file that declares no set and is not UTF-8.

- **`-m NAME`**\
  Use a macro package. The names an and man mean the macros of man(7), doc and mdoc those of mdoc(7), and andoc and mandoc whichever of them a page uses. The usual spellings are `-man`, `-mdoc`, and `-mandoc`. The names cs, de, den, en, fr, it, ja, sv, and zh mean the settings for Czech, German in its traditional and in its new spelling, English, French, Italian, Japanese, Swedish, and Chinese: the titles of the sections that .TH adds, the space after a sentence, and where a line may end. A document asks for them with `.mso`, as in `.mso` fr.tmac. Any other one is a file NAME.tmac or tmac.NAME in a FOLDER of `-M` or of `GROFF_TMAC_PATH`.

- **`-M FOLDER`**\
  Look for packages of macros in FOLDER. This option can be repeated.

- **`-n NUMBER`**\
  Number the first page NUMBER.

- **`-o LIST`**\
  Print only these pages, such as 1,4-6,9-.

- **`-P OPTION`**\
  Pass an option to the output stage: `-c` and `-h` as here, and `-i` for slanted rather than underlined text.

- **`-p`**\
  Draw the pictures between .PS and .PE, as [pic(1)](pic.md) does. No other program is needed.

- **`-R`**\
  Run refer on a file that has requests for it. That program must be in PATH.

- **`-r NAME=NUMBER`**\
  Set a register. Without =, the name is the first letter. For manual pages, LL is the line length, LT the title length, IN the indentation, HY the hyphenation, and `cR=0` makes pages.

- **`-T DEVICE`**\
  Write utf8, latin1, or ascii text. Other devices are ignored.

- **`-t`**\
  Set the tables between .TS and .TE, as [tbl(1)](tbl.md) does. No other program is needed.

- **`-U`**\
  Allow a document to run commands and write files. Use it only for a document that you trust.

- **`-V`**\
  Print the groff command that would do the same, and exit.

- **`-w KIND`**, **`-W KIND`**\
  Give warnings of a kind, or none of it. The kinds that are given without `-w` are break, for a line that cannot be broken or adjusted, char, file, font, number, and space, for a request without a space before its argument. The others are mac and reg, for macros, strings, and registers without a definition, each of which is named once, el, for `.el` without `.ie`, and syntax, for a missing parenthesis. The kind all is every one but mac and reg, and w is every one. The kind missing is for a request without a name or a number that it needs, and di for the end of a diversion without its beginning. The kinds color, delim, escape, ig, input, range, right-brace, scale, and tab are accepted, but nothing is found of them, though the original does find some.

- **`-z`**\
  Print only the diagnostics.

- **`-S`**\
  Let the document run no commands and write no files. That is the usual way. Of `-S` and `-U`, the last one counts.

- **`-b`**, **`-C`**, **`-e`**, **`-q`**, **`-s`**\
  Accepted for compatibility. For equations, use [neqn(1)](neqn.md) before nroff, or groff `-e` `-Tutf8`.

- **`-E`**\
  Print no warnings.

- **`--help`**\
  Show the help and exit.

- **`-v`**, **`--version`**\
  Show the version and exit.

## Language

The requests and escapes of roff that matter on a terminal work: filling, adjustment, hyphenation in English, French, and German, indentation, tabs, fields, fonts, macros, strings, registers, conditions, loops, diversions, environments, traps, and titles. Typesetter requests, such as those for kerning and point sizes, are accepted and have no effect on a terminal; [groff(1)](groff.md) and [troff(1)](troff.md) have them for paper. The requests that run programs or write files (`.pso`, `.sy`, `.open`, `.opena`, and `.pi`) are refused without `-U`.

Lines drawn straight across or down, as [tbl(1)](tbl.md) draws the boxes around its tables, come out in characters, with joints where two of them meet. Other shapes leave their room blank.

A line that ends within the name after an escape, a macro without its end, and lines to leave out that go on to the end of the file are errors, which are named with their line. In a page for [man(1)](man.md), the text after a .UR or .MT without its end is shown like any other.

Control characters in the input are left out on every device, those that are valid input with a warning. A backspace moves back one column. A message shows a control character from the input as its code, such as \\\[u009B].

With the macros for manual pages, `.so`, `.mso`, and `.cf` read regular files only, not a device or a pipe. A column of a table is no wider than 1000 characters when the format sets its width, and the space between two columns or rows is no more than 1000.

The patterns that divide German words are of another edition than the original's, so some words are divided at another place. Words in Czech, Italian, and Swedish are not divided. A table that is longer than a page keeps the lines between its columns, which the original leaves out. The text of a link that is longer than a line is set like any other text.

With `-mdoc`, .Nm without a name shows the first one that the page gave, in any section. The original shows none unless the section NAME, by that title, gave it, and so leaves gaps in translated pages. A page that does not begin with .Dd still gets its title lines, and a command that is not one of mdoc's is passed over without a message.

## Exit status

0 on success, 1 when a file could not be read or formatted, or a picture had a mistake and was left out, and 2 for a usage error. Warnings do not change the status.

## Environment

- **`GROFF_TMAC_PATH`**\
  Folders of packages, separated by colons, after those of `-M`.

- **`GROFF_TYPESETTER`**\
  The device when there is no `-T`.

- **`GROFF_NO_SGR`**\
  When set, overstrike as with `-c`.

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**, **`LESSCHARSET`**\
  When neither of those names a device, the first of these that is set chooses it by the character set in its value. The default is ascii.

## Related

[groff(1)](groff.md), [grotty(1)](grotty.md), [man(1)](man.md), [neqn(1)](neqn.md), [pic(1)](pic.md), [tbl(1)](tbl.md), [zsoelim(1)](zsoelim.md), [catman(8)](catman.md)

[Manual page](../../userland/man/pages/man1/nroff.1) · [All commands](README.md)
