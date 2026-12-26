<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tic.1. Do not edit it by hand. -->

# tic

Compile terminal descriptions.

Compared with **GNU ncurses 6.5+20250216**, the version in Debian 13, in all of its [12 test cases](../../userland/tic/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Install a description for yourself.

```sh
tic -x terminal.ti
```

Check a file.

```sh
tic -c -x terminal.ti
```

Print a file as termcap.

```sh
tic -C terminal.ti
```

## Usage

```
tic [options] file
```

Compile terminal descriptions into term(5) files. They go into the directory of `-o`, or else the one named in TERMINFO, or `.terminfo` in the home directory. A dash is standard input. Both terminfo and termcap source are read, and use= references are resolved.

With one of `-C`, `-I`, `-K`, and `-L`, print the descriptions instead, as [infotocap(1)](infotocap.md) and [captoinfo(1)](captoinfo.md) do. That page tells what termcap leaves out for its size.

Mistakes in the source are reported on standard error with their line, column, and terminal.

## Options

- **`-o directory`**\
  Install below this directory.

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
  Print terminfo.

- **`-K`**\
  Print termcap in the form that BSD reads: \\072 for a colon, and no string that needs more than BSD's operators.

- **`-L`**\
  Print terminfo with the long names of the capabilities.

- **`-N`**\
  Leave out what a termcap entry takes for granted, such as a bell and a carriage return.

- **`-q`**\
  Leave out the comments of the source.

- **`-Q[n]`**\
  With terminfo output, print each entry in its compiled form instead: in hexadecimal for 1, in base64 for 2, and in both for 3. TERMINFO may hold either. An entry with use= is printed whole. Termcap output stays as it is.

- **`-R system`**\
  Only the capabilities that an older system had: SVr1, Ultrix, HP, AIX, or BSD. Any other name leaves out nothing.

- **`-r`**\
  Put in the place of each use= or tc= what it names, also in termcap that is printed.

- **`-s`**\
  Tell how many entries were installed, and where.

- **`-T`**\
  Do not keep to the size limits of old programs: 1023 bytes for termcap, and 4096 for terminfo.

- **`-t`**\
  Leave out the capabilities that are commented out, also those that termcap cannot express.

- **`-U`**\
  Print what the source says, without the defaults of termcap.

- **`-v[n]`**\
  Tell on standard error how the output is sorted, its width, and its form.

- **`-W`**\
  With `-w` and terminfo output, break a string that is longer than a line.

- **`-w[n]`**\
  The width of the output, 60 columns by default.

- **`-x`**\
  Keep capabilities that no table names. Otherwise each is reported and left out.

- **`-V`**\
  Print the version.

## Limits

A description that the reference misreads is read by its own rules here. A canceled flag, such as am@, stays canceled, while the reference prints it as set. The capability after an empty field, such as km in "am,, km", is kept. A digit that a termcap string has as an escape, as in `k1=\06123`, belongs to the string, while the reference takes it for a delay.

On the first line of a terminfo description, a flag that no table names stays in the description, as in "demo|Demo terminal,AX, cols#80,", and as with the reference. On a line of its own, AX is a capability.

With `-L`, a backslash is printed twice, as in the source; the reference prints one, which reads back as something else.

A map of line characters is not made from the capabilities that XENIX and AIX had for them (box1, G1, and others).

The number of parameters in a string is not compared with what its capability takes, and a name that two entries have is not reported.

With `-K` alone the reference installs the entries, over those that are there. Here it prints termcap, and installs nothing.

As root, descriptions also go into the home directory by default, not into `/etc/terminfo`.

A capability that no table names and that is canceled (foo@) leaves no mark in the compiled entry.

With `-Q` and several entries, each is printed once; the reference prints the earlier ones again before each of them, and puts the names of use= after the compiled text.

## Related

[captoinfo(1)](captoinfo.md), [infocmp(1)](infocmp.md), [infotocap(1)](infotocap.md), [toe(1)](toe.md), terminfo(5)

[Manual page](../../userland/man/pages/man1/tic.1) · [All commands](README.md)
