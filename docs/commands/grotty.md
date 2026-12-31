<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/grotty.1. Do not edit it by hand. -->

# grotty

Print the output of troff on a terminal.

Compared with **GNU groff 1.23.0**, the version in Debian 13, in 28 of its [31 test cases](../../userland/grotty/suite).

> [!NOTE]
> **Limits:** Only lines straight across or down are drawn. The places of other drawings stay empty.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Links](#links) · [Exit status](#exit-status) · [Environment](#environment) · [Related](#related)

## Examples

```sh
troff -Tutf8 notes.roff | grotty -i
```

## Usage

```
grotty [-dfho] [-i|-r] [FILE...]
grotty -c [-bBdfhouU] [FILE...]
```

Read the output of troff with `-Tutf8`, `-Tlatin1`, or `-Tascii` from each FILE, or from standard input, and write text for a terminal. [groff(1)](groff.md) and [nroff(1)](nroff.md) do this by themselves. Options for this program go through their `-P`.

## Options

- **`-c`**\
  Show bold and underlined text by overstriking, as printers and pagers know it, and leave out colors and links. The default is terminal control sequences.

- **`-b`**, **`-u`**\
  With `-c`, print bold characters once, or do not underline.

- **`-B`**, **`-U`**\
  With `-c`, show characters that are bold and italic as bold only, or as underlined only.

- **`-d`**\
  Leave out the lines that a document draws.

- **`-f`**\
  End a page whose last line is empty with a form feed.

- **`-h`**\
  Use tabs for wide spaces.

- **`-i`**, **`-r`**\
  Slant italic text, or show it in reverse, instead of underlining it.

- **`-o`**\
  Print only the last of the characters in one place.

- **`--help`**\
  Show the help and exit.

- **`-v`**, **`--version`**\
  Show the version and exit.

`-F` *FOLDER* is accepted and has no effect.

## Links

\\X'tty: link *ADDRESS*' begins a link, and \\X'tty: link' ends it. It becomes the control sequence that terminals and [less(1)](less.md) know. The macros for manual pages use it.

## Exit status

0 on success, 1 after a usage error, and 3 when the input is no output of troff.

## Environment

- **`GROFF_NO_SGR`**\
  When set, overstrike as with `-c`.

## Related

[groff(1)](groff.md), [less(1)](less.md), [nroff(1)](nroff.md), [troff(1)](troff.md)

[Manual page](../../userland/man/pages/man1/grotty.1) · [All commands](README.md)
