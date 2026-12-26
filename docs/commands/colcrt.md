<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/colcrt.1. Do not edit it by hand. -->

# colcrt

Show underlines and half-line motion on a terminal.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 12 of its [15 test cases](../../userland/colcrt/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Put the blank of a form on a row of dashes:

```
  $ printf 'Name: ____\n' | colcrt
  Name:
        ----
```

Show a page without its underlines:

```
  colcrt - page.txt
```

## Usage

```
colcrt [-2] [-] [file ...]
```

Read the files in order, or standard input, and write the text so that a terminal without half-line motion can show it. Each underline becomes a dash on a row of its own beneath the text. Text that ESC 9 moves half a line down, or ESC 8 half a line up, is put on the row between two lines, and ESC 7 goes up a whole line.

A row between two lines is printed only when something is on it, and blank lines after the first line are left out unless an option keeps them.

## Options

- **`-`**, **`--no-underlining`**\
  Leave the underlines out, and keep every blank line.

- **`-2`**, **`--half-lines`**\
  Print the row between two lines even when it is empty, and keep every blank line.

- **`-h`**, **`--help`**\
  Show a short help text.

- **`-V`**, **`--version`**\
  Show the version.

## Limits

A line holds 132 columns, and what is beyond them is left out. A last line without a newline gets none, unless it has 132 columns or more. A character takes one column, however wide the terminal draws it.

A tab at a tab stop stays where it is, so a tab at the start of a line does not indent it. Carriage returns and backspaces do not move back, and no other control character is printed, so a letter that was struck twice to make it bold shows twice. The original does the same.

Where the original drops the rest of a line, colcrt keeps it: after ESC 9 and after any other escape sequence, and in input that is not valid text, where the original stops with an error. From a pipe, the original can also lose the lines after one of more than 132 columns. An escape character is left out together with the character after it. The original takes ESC 7 for one column back, and ESC 8 for nothing.

At most 128 lines up are kept for ESC 7 and ESC 8.

## Related

[col(1)](col.md), [colrm(1)](colrm.md), [ul(1)](ul.md)

[Manual page](../../userland/man/pages/man1/colcrt.1) · [All commands](README.md)
