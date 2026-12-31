<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/infocmp.1. Do not edit it by hand. -->

# infocmp

Print or compare terminal descriptions.

Compared with **GNU ncurses 6.5+20250216**, the version in Debian 13, in all of its [34 test cases](../../userland/infocmp/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

How a terminal inside tmux differs from xterm:

```
    infocmp -d tmux-256color xterm-256color
```

Take your terminal's description to a system that does not know it:

```
    infocmp -x | ssh host 'tic -x -o ~/.terminfo -'
```

What a terminal is sent at its start:

```
    infocmp -i xterm
```

## Usage

```
infocmp [option ...] [-A directory] [-B directory] [terminal ...]
infocmp -F [option ...] file file
```

Print the compiled description of a terminal as terminfo source. Without a name, take the terminal in TERM.

With two names, print how they differ: `F:T` says that only the second has a flag, and `NULL` stands for a number or a string that is not there. One name with `-c`, `-d`, `-n`, or `-u` is compared to the terminal in TERM. These options take more than two names too.

Descriptions are looked for in TERMINFO, `.terminfo` in the home directory, the places in `TERMINFO_DIRS`, `/etc/terminfo`, `/lib/terminfo`, and `/usr/share/terminfo`. TERMINFO names a directory to look in first, or holds a compiled entry itself: hex: or b64: with the entry in hexadecimal or base64, as `-Q` prints it. Each place in `TERMINFO_DIRS`, with colons between them, may do the same.

## Options

### What to print

- **`-d`**\
  What differs between two terminals. Of more than two, the first is compared with the second alone, as with the reference.

- **`-c`**\
  What all have with the same value. A flag that none has counts too.

- **`-n`**\
  The numbers and strings that none has.

- **`-u`**\
  The first terminal as a source that builds on the others: what it changes, what it cancels, and a use= for each of them.

- **`-F`**\
  How two files of descriptions in source form differ. A file of `-` is standard input. Two descriptions belong together when they share a name; the text at the end of the names does not count. Those that belong to more than one are named on standard error. Then come those that only one file has, those that say the same, and the differences of the others. What a description takes from another with use= is not filled in: a `use:` line shows where the two name others. The same ones in another order are no difference, although the first of them that has a capability gives it. A `?` is a flag that a description cancels. The capabilities always have their terminfo names, and their order.

- **`-i`**\
  What the strings do that start and reset the terminal: is1 to is3, rs1 to rs3, smcup, rmcup, smkx, and rmkx. Each part is shown in braces, by the capability that sends the same, or else by what the standards call it: SGR for colors and looks, ECMA and DEC for modes that are set (+) or reset (`-`), and names such as RIS and DECSTR. What has no name is printed as it is. Of several terminals the first is explained.

- **`-I`**\
  Terminfo, by the order of the long names. This also prints what only termcap had, such as OTbs.

- **`-l`**\
  Terminfo, by the order of its names, as without an option.

- **`-L`**\
  Terminfo with the long names.

- **`-C`**\
  Termcap, with what the BSD systems had. What does not fit in 1,023 bytes is left out in steps, and a comment names each.

- **`-K`**\
  Termcap that BSD's library reads.

- **`-r`**\
  With `-C`, also what the BSD systems did not have.

- **`-T`**\
  Termcap at any length.

- **`-R system`**\
  Only what this older system had: SVr1, Ultrix, HP, AIX, or BSD.

- **`-e`**\
  An initializer for a structure in C.

- **`-E`**\
  The tables in C that `-e` names. Both options may be given. The numbers are of type short, or of type int if one of them is above 32767.

- **`-Q n`**\
  The compiled entry in hexadecimal (1), base64 (2), or both (3). It is whole with `-u` too, for a compiled entry builds on no other.

- **`-x`**, **`-a`**\
  Also capabilities that no table names.

- **`-t`**\
  Leave out the capabilities that are commented out, also those that termcap cannot express.

- **`-U`**\
  Taken as by [tic(1)](tic.md). A compiled entry has nothing left to fill in.

### How to print it

- **`-s d|i|l|c`**\
  Sort the capabilities of each kind by their place in the database, their terminfo names, the long names, or the termcap names.

- **`-0`**, **`-1`**\
  All capabilities on one line, or one on each line.

- **`-w n`**\
  Lines of this width. The usual one is 60.

- **`-W`**\
  With `-w`, break a string that is longer than a line.

- **`-f`**\
  Print a string with conditions over several lines, indented by its conditions.

- **`-g`**, **`-G`**\
  Print character constants, such as %'x', as numbers, such as `%{120}`, or the other way around.

- **`-p`**\
  Compare strings without their padding.

- **`-q`**\
  No headings, and `-` for a value that is not there.

### Where to look

- **`-A directory`**\
  Look for the first terminal here.

- **`-B directory`**\
  Look for the others here.

- **`-D`**\
  Print the places where descriptions are looked for and that are there.

### About the program

- **`-v n`**\
  Tell what is done on standard error, with n above 0.

- **`-V`**\
  Print the version.

## Limits

With `-i`, a mode is followed by the next part of the string: {DEC+1049} stands alone, where the reference goes on with some of its digits. A file that `-F` cannot read, or fewer than two files, ends it with status 1.

With `-L`, a backslash is printed twice, as in the source, so that it reads back as the same.

With `-R HP`, the escape characters in meml and memu are printed as \\E, and not as they are. With `-C` and `HP` or `AIX`, bs is left out, which those systems did not have. With `-R AIX`, box1 has the characters of the terminal, also for mach-gnu and mach-gnu-color.

With `-x` and more than two terminals, the capabilities that no table names are compared as the others are.

With `-C` and `-W`, the length that a warning tells can be some bytes less than the reference's.

A quotation mark or a backslash in a terminal's names is written as an escape by `-E`, so that a compiler takes it. For the same reason the names in C of a terminal such as 3b1 start with an underscore, and the numbers are of type int where a short would cut one.

With `-u`, a number is printed when an earlier one of the others cancels it and a later one has it, so that the source compiles to the same entry.

Every description in `TERMINFO_DIRS` is read.

## Related

[infotocap(1)](infotocap.md), [tic(1)](tic.md), [toe(1)](toe.md), terminfo(5)

[Manual page](../../userland/man/pages/man1/infocmp.1) · [All commands](README.md)
