<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tbl.1. Do not edit it by hand. -->

# tbl

Lay out tables for troff.

Compared with **GNU groff 1.23.0**, by the places of all that is on a page, but not in its suite, which has [9 test cases](../../userland/tbl/suite).

> [!NOTE]
> **Limits:** A table that has a mistake in its options or its format is left out, and a message says where the mistake is.

## Examples

```
.TS
box tab(;);
cb s, l n.
Weights
_
iron;7.87
gold;19.3
.TE
```

```sh
tbl weights.roff | nroff
```

## Usage

```
tbl [-C] [FILE...]
```

Copy each FILE, or standard input, and turn the tables between its lines .TS and .TE into requests for [troff(1)](troff.md) or [nroff(1)](nroff.md). A FILE of `-` is standard input. [groff(1)](groff.md) and [nroff(1)](nroff.md) do this with their option `-t`, and [man(1)](man.md) always does.

With .TS H, the rows before a line .TH are a heading that comes again on each page, when a package of macros has these requests.

## Options

- **`-C`**\
  Know .TS and .TE whatever character follows them.

- **`--help`**\
  Show the help and exit.

- **`-v`**, **`--version`**\
  Show the version and exit.

## Language

A table has up to three parts: a line of options that ends with a semicolon, a format that ends with a period, and the data.

### Options

- **`center`**, **`expand`**\
  put the table in the middle, or make it as wide as the line

- **`box`**, **`doublebox`**, **`allbox`**\
  draw one line around it, two lines, or lines around every entry

- **`tab(c)`**, **`decimalpoint(c)`**\
  the character between entries, which is a tab, and the one in numbers

- **`delim(xy)`**\
  the characters around the equations in it, for [eqn(1)](eqn.md)

- **`linesize(n)`**\
  how thick its lines are, in points

- **`nospaces`**, **`nowarn`**\
  leave out the spaces around entries, and warnings about tables that are too wide

nokeep and experimental are accepted. Here a table may always go on across pages.

### Format

Each line or part between commas is for one row, and the last one is for all rows after it. It has a letter for each column:

- **`l`**, **`r`**, **`c`**\
  left, right, or in the middle

- **`n`**\
  a number, set so that the points are below one another

- **`a`**\
  left, in a column whose widest entry is in the middle

- **`s`**, **`^`**\
  part of the entry to the left, or of the one above

- **`_`**, **`=`**\
  a line, or two of them

- **`|`**, **`||`**\
  a line down between two columns, or two of them

A letter can have more after it: `b`, `i`, or `fF` for a font, `pn` for a size, `vn` for the space between lines, `w(n)` for a width, `e` for columns of the same width, `x` for a column that takes the room left on the line, `t` and `d` for the top and the bottom of the rows that an entry spans, `u` for half a line up, `z` for an entry whose width does not count, `mname` for a macro to run, and a number for the space after the column.

### Data

Each line is a row, with its entries between tabs. A line that is `_` or `=` draws one or two lines across. An entry can be:

- **`_`**, **`=`**, **`\_`**\
  a line, two lines, or a short line

- **`\^`**\
  part of the entry above

- **`\Rc`**\
  the character c, again and again for the width of the column

- **`T{`**, **`and later T} at the start of a line`**\
  text that is filled to the column's width

A line .T& begins another format, and other lines with a period and a letter go to troff.

## Exit status

0 on success, also when a table had a mistake, 1 when the command line had one, and 3 when a file could not be read.

## Related

[eqn(1)](eqn.md), [groff(1)](groff.md), [nroff(1)](nroff.md), [pic(1)](pic.md), [troff(1)](troff.md)

[Manual page](../../userland/man/pages/man1/tbl.1) · [All commands](README.md)
