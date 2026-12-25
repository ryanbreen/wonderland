<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ul.1. Do not edit it by hand. -->

# ul

Render overstruck text for a terminal.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [15 test cases](../../userland/ul/suite).

## Usage

```
ul [OPTION]... [FILE]...
```

Read files or standard input. Translate underscore overstrikes into underlining and repeated letters into bold text for the selected terminal. Text between control-N and control-O is in the alternate characters, and shows in reverse video. Text that is two of these at once stands out in one way, reverse video on most terminals.

An escape and 7 moves up a line, an escape and 8 up half a line, and an escape and 9 down half a line. Text half a line up is underlined and faint, and text half a line down is faint. Any other escape ends the program with status 1.

A letter typed over a different one replaces nothing: the first one stays, and so does the rest of the line, which the original drops.

## Options

- **`-i`**, **`--indicated`**\
  Show emphasis on a separate line below the text: `_` under underlined text, ! under bold, g under the alternate characters, ^ under raised text, v under lowered, and X under two of these at once.

- **`-t`**, **`-T`**, **`--terminal TYPE`**\
  Select a terminal description in place of TERM.

## Files

The terminal's entry comes from the terminfo database. Without the database, the common terminals are built in, and any other is taken for a dumb one.

## Related

[colcrt(1)](colcrt.md), [man(1)](man.md), [nroff(1)](nroff.md), terminfo(5)

[Manual page](../../userland/man/pages/man1/ul.1) · [All commands](README.md)
