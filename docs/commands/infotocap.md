<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/infotocap.1. Do not edit it by hand. -->

# infotocap

Translate terminfo into termcap.

Compared with **GNU ncurses 6.5+20250216**, the version in Debian 13, in all of its [13 test cases](../../userland/infotocap/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Print the terminal's description as termcap, whole.

```sh
infocmp | infotocap -T -
```

One capability on each line, and only those of BSD.

```sh
infotocap -1 -R BSD terminals.ti
```

See whether the entries of a file fit.

```sh
infotocap -c terminals.ti
```

Read a long terminfo string.

```sh
infocmp xterm | infotocap -I -f -1 -
```

Take a description along to a machine that lacks it.

```
export TERMINFO=$(infocmp -x | infotocap -I -x -q -0 -Q2 -)
```

## Usage

```
infotocap [options] file
```

Read terminfo descriptions and print them as termcap, with the comments between them. A dash is standard input. Termcap source is read too.

The capabilities of an entry are sorted by their termcap names: flags, then numbers, then strings. A string that termcap cannot express is printed as a comment, with two dots before its name.

Programs that read termcap often have room for 1023 bytes. An entry that is longer loses, in this order and only as far as needed, what is commented out, the string for all attributes (sa), the map of line characters (ac), what BSD's termcap did not have, and function keys. A comment before the entry names each of these. An entry that is still longer is printed whole, with a warning. `-T` prints everything instead.

Mistakes in the source are reported on standard error with their line, column, and terminal, and the rest is translated. The status is then still 0. A source that cannot be read or has no entry at its start gives 1.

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
  Print termcap, which is the default.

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
  Print terminfo.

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

With `-Q` and several entries, each is printed once; the reference prints the earlier ones again before each of them, and puts the names of use= after the compiled text.

## Related

[captoinfo(1)](captoinfo.md), [infocmp(1)](infocmp.md), [tic(1)](tic.md), terminfo(5)

[Manual page](../../userland/man/pages/man1/infotocap.1) · [All commands](README.md)
