<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/captoinfo.1. Do not edit it by hand. -->

# captoinfo

Translate termcap into terminfo.

Compared with **GNU ncurses 6.5+20250216**, the version in Debian 13, in all of its [6 test cases](../../userland/captoinfo/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Translate an old file.

```sh
captoinfo /etc/termcap
```

One capability on each line, for one terminal.

```sh
captoinfo -1 -e vt100 terminals.tc
```

Translate the description that TERMCAP holds for this terminal.

```sh
captoinfo
```

## Usage

```
captoinfo [options] [file]
```

Read termcap descriptions and print them as terminfo, with the comments between them. A dash is standard input. Terminfo source is read too.

Without a file, TERMCAP holds a description or names a file, and only the terminal that TERM names is printed, whatever `-e` says. If TERMCAP or TERM is not set, all of `/etc/termcap` is printed.

A termcap entry takes some capabilities for granted, such as a bell and a carriage return. They are added, and so is the map of a VT100's line characters when the entry has strings that start and stop them.

Mistakes in the source are reported on standard error with their line, column, and terminal, and the rest is translated.

## Options

- **`-1`**\
  One capability on each line.

- **`-0`**\
  All capabilities on one line.

- **`-a`**\
  Keep the capabilities that a dot before the name comments out, with their dots. Also takes capabilities that no table names, as `-x` does.

- **`-c`**\
  Check the source, and print nothing but what is wrong with it, what would be left out for its size, and the length of an entry that stays too long.

- **`-C`**\
  Print termcap.

- **`-D`**\
  Print the directories where compiled descriptions are looked for.

- **`-e names`**\
  Only the entries with one of these names, with commas between them. A name may be the description too. A value with a slash is a file with one name on each line; without a name in it, no entry is taken.

- **`-f`**\
  Print a string with conditions over several lines, indented by its conditions.

- **`-g`**\
  Print character constants, such as %'x', as numbers, such as `%{120}`.

- **`-G`**\
  Print number constants as characters, where the character can be printed.

- **`-I`**\
  Print terminfo, which is the default.

- **`-K`**\
  Print termcap in the form that BSD reads: \\072 for a colon, and no string that needs more than BSD's operators.

- **`-L`**\
  Print terminfo with the long names of the capabilities.

- **`-N`**\
  Leave out what a termcap entry takes for granted, such as a bell and a carriage return. Terminfo output then keeps what only termcap had, such as OTbs, and has its strings as `-L` writes them.

- **`-q`**\
  Leave out the comments of the source.

- **`-o directory,-s`**\
  Taken, but these only change what [tic(1)](tic.md) does when it installs entries.

- **`-Q[n]`**\
  With terminfo output, print each entry in its compiled form instead: in hexadecimal for 1, in base64 for 2, and in both for 3. TERMINFO may hold either, and so may a place in `TERMINFO_DIRS`. An entry with use= is printed whole. Termcap output stays as it is.

- **`-R system`**\
  Only the capabilities that an older system had: SVr1, Ultrix, HP, AIX, or BSD. Any other name leaves out nothing.

- **`-r`**\
  Put in the place of each use= or tc= what it names, also in termcap that is printed.

- **`-T`**\
  Do not keep to the size limits of old programs: 1023 bytes for termcap, and 4096 for terminfo.

- **`-t`**\
  Leave out the capabilities that are commented out, also those that termcap cannot express.

- **`-U`**\
  Print what the source says, without the defaults of termcap.

- **`-v[n]`**\
  Tell on standard error how the output is sorted, its width, and its form.

- **`-W`**\
  With `-w`, break a string that is longer than a line.

- **`-w[n]`**\
  The width of the output, 60 columns by default.

- **`-x`**\
  Keep capabilities that no table names. Otherwise each is reported and left out.

- **`-V`**\
  Print the version.

## Limits

A description that the reference misreads is read by its own rules here. A canceled flag, such as am@, stays canceled, while the reference prints it as set. The capability after an empty field, such as km in "am,, km", is kept. A digit that a termcap string has as an escape, as in `k1=\06123`, belongs to the string, while the reference takes it for a delay.

On the first line of a terminfo description, a flag that no table names, or a name that starts with a capital, belongs to the description, as in "demo|Demo terminal,AX, cols#80,". On a line of its own, AX is a capability. So `-0` can print an entry that loses AX when it is compiled again. All of this is as with the reference; `-1` prints a form that loses nothing.

With `-L` or `-N`, a backslash is printed twice, as in the source; the reference prints one, which reads back as something else.

What only XENIX and AIX had is not translated: no map of line characters is made from box1, G1, and others, and PS is not taken for pf.

With `-R HP`, the escape characters in meml and memu are printed as \\E; the reference prints the characters themselves.

With `-a`, a capability behind two dots stays commented out; the reference takes it as if it had none. A termcap string that no table names has its parameters translated, as others have; the reference leaves them.

The closer checks that the reference makes with `-cv` are not made: the two forms of a string, the number of its parameters, a missing sgr, a terminal without cursor addressing, keys that send the same, and rmacs and smacs without enacs. Without `-v`, these are not reported: two entries with the same first name, hardware tabs of another width than 8, and an operator that termcap does not have. A length that `-c` tells can differ by a few bytes, and so can the entries that it warns of.

The `-D` list names every directory that would be looked in, also those that do not exist. The reference's list differs.

When the file that TERMCAP names is missing, that is an error. The reference reads its name as a description.

With `-Q` and several entries, each is printed once; the reference prints the earlier ones again before each of them, and puts the names of use= after the compiled text.

## Related

[infotocap(1)](infotocap.md), [infocmp(1)](infocmp.md), [tic(1)](tic.md), terminfo(5)

[Manual page](../../userland/man/pages/man1/captoinfo.1) · [All commands](README.md)
