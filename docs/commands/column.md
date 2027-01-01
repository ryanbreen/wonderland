<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/column.1. Do not edit it by hand. -->

# column

Arrange lines in columns, or line up their fields as a table.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [58 test cases](../../userland/column/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Environment](#environment) · [Notes](#notes) · [Related](#related)

## Examples

Line up a file with commas as a table, and name its columns.

```sh
column -t -s, -N item,count,note -R count -W note data.csv
```

Show who started each process.

```sh
ps -eo pid,ppid,comm | column -r 3 -i 1 -p 2
```

## Usage

```
column [OPTION]... [FILE]...
```

Print the lines of each FILE, or of standard input, in as many columns as fit, down the first column and then the next. With `-t`, split each line into fields, and line up the fields. Empty lines are left out.

The width is `-c`, the variable COLUMNS, that of the terminal, or 80.

## Options

- **`-c`**, **`--output-width N`**\
  Fit N characters. unlimited, or 0, is no limit.

- **`-x`**, **`--fillrows`**\
  Fill the first row and then the next.

- **`-S`**, **`--use-spaces N`**\
  Put at least N spaces between columns, and no tabs.

- **`-L`**, **`--keep-empty-lines`**\
  Do not leave out empty lines.

- **`-h`**, **`--help`**, **`-V`**, **`--version`**\
  Print the usage or the version.

### Tables

- **`-t`**, **`--table`**\
  Make a table. The other options here need `-t`, `-J`, or `-r`.

- **`-s`**, **`--separator CHARS`**\
  Each of CHARS ends a field. Without this, any number of spaces and tabs does.

- **`-o`**, **`--output-separator TEXT`**\
  Print TEXT between columns, and not two spaces.

- **`-l`**, **`--table-columns-limit N`**\
  Take the rest of the line as field N.

- **`-N`**, **`--table-columns NAMES`**\
  Name the columns. NAMES has commas between, and empty names are left out.

- **`-C`**, **`--table-column PROPERTIES`**\
  Describe the first column, then the second with another `-C`, and so on. PROPERTIES has commas between: `name=TEXT`, right, trunc, wrap, noextreme, hidden, and `json=TYPE`, where TYPE is string, number, float, boolean, array-string, or array-number. Others are passed over. `-C` and `-N` exclude each other.

- **`-d`**, **`--table-noheadings`**\
  Do not print the names.

- **`-e`**, **`--table-header-repeat`**\
  Print the names again after as many rows as the terminal has.

- **`-O`**, **`--table-order COLUMNS`**\
  Put these columns first.

- **`-H`**, **`--table-hide COLUMNS`**\
  Do not print these columns.

- **`-R`**, **`--table-right COLUMNS`**\
  Align these columns to the right.

COLUMNS holds names, numbers from 1, and numbers from the last column, such as `-1`, with commas between. The lists of the other options, but not that of `-O`, can also hold ranges, such as 2-4, and a dash for the columns without a name. There, 0 alone is every column.

### Tables that are too wide

A table can be wider than the output, unless one of these options says which columns can give way.

- **`-T`**, **`--table-truncate COLUMNS`**\
  Cut the cells of these columns.

- **`-W`**, **`--table-wrap COLUMNS`**\
  Print the cells of these columns on more lines.

- **`-E`**, **`--table-noextreme COLUMNS`**\
  Do not let the longest cells of these columns set the width. Such a cell runs over, and the rest of its row is on the next line. Without `-E`, this is so for the last column.

- **`-m`**, **`--table-maxout`**\
  Fill the whole width. In a very narrow output, a column can then give up all of its width, and is left out.

### Trees

- **`-r`**, **`--tree COLUMN`**\
  Draw a tree in this column. It takes both of the next options.

- **`-i`**, **`--tree-id COLUMN`**\
  The column that has the ID of each row.

- **`-p`**, **`--tree-parent COLUMN`**\
  The column that has the ID of the row above it in the tree.

### JSON

- **`-J`**, **`--json`**\
  Print the table as JSON. It takes `-N` or `-C`.

- **`-n`**, **`--table-name NAME`**\
  Name the table. The name is table without this.

## Limits

A file that cannot be read makes the exit status 1, whatever else was printed, and a NUL byte does not end a line. A tree of more than 192 levels is printed as a list.

Which columns of a table that is too wide give way, and by how much, is as in the original. Where the widths in two columns are the same but in another order, rounding can make it the other column. With the lines "a bbb", "aaa b", and "aaaaaa bbbbbb", `-t` `-T` 0 `-c` 8 leaves 5 characters for the first column, and the original 2.

## Environment

In the C locale, only ASCII is text. Every other byte of the input is printed as \\xNN, as it is in any locale where it is not UTF-8.

## Notes

The original takes width= and strictwidth in PROPERTIES too, but they do nothing there, and other properties of that column are lost with `width=`. Here, they are passed over alone.

Where the original wraps a cell of a tree, it leaves out some of its text, which this one does not. A color ends with a cell that is cut, and with each line of one that is wrapped, and goes on in the next line. The original prints the sequence of the color as text there. Other sequences in text that is cut off, such as one that erases a line, are cut off too. With `json=number`, the original prints any text without quotation marks, and this one only numbers.

In the C locale, the original does not finish some tables with a heading that is not ASCII, and prints part of a byte twice where it wraps a cell of such text. This one does neither.

## Related

[paste(1)](paste.md)

[Manual page](../../userland/man/pages/man1/column.1) · [All commands](README.md)
