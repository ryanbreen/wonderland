<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/toe.1. Do not edit it by hand. -->

# toe

List the terminals that have a description.

Compared with **GNU ncurses 6.5+20250216**, the version in Debian 13, in all of its [10 test cases](../../userland/toe/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Which of your own descriptions stand in for one of the system's:

```
    toe -as | grep '^\*.*[*+].*:'
```

What the descriptions that another program prints are built on:

```
    zcat terminals.gz | toe -u /dev/stdin
```

## Usage

```
toe [-ahs] [directory ...]
toe -u source
toe -U source
```

Print the first name of each terminal that the directories have a compiled description for, a tab, and what the description calls it. The order is that of the directories.

Without a directory, list the first place that is there: TERMINFO, `.terminfo` in the home directory, the places in `TERMINFO_DIRS`, `/etc/terminfo`, `/lib/terminfo`, and `/usr/share/terminfo`. A place counts even when it is empty.

## Options

- **`-a`**\
  List all of these places, and not only the first.

- **`-h`**\
  Print the name of each place above its terminals.

- **`-s`**\
  Sort by name. With more than one place, list each terminal once, after a column for each place. A star says that the place has the terminal, and a plus sign that its description is the same as in the place before that has it. The places are listed first.

- **`-u source`**\
  For each description in this terminfo or termcap source, list the ones that it is built on with use= or `tc=`.

- **`-U source`**\
  For each description in this source, list the ones that are built on it. For both options, `-` is a file of that name, as with the reference, and `/dev/stdin` is standard input.

- **`-v[n]`**\
  Taken, and without effect, as with the reference.

- **`-V`**\
  Print the version.

## Limits

The reference tells descriptions apart by a sum over their contents, so that it also marks some that differ, such as one with 80 columns and one that has 80 for something else, with a plus sign. Here a plus sign means that they are the same.

Of several relative directories the reference lists only the start of the first one. All are listed here.

## Related

[infocmp(1)](infocmp.md), [tic(1)](tic.md)

[Manual page](../../userland/man/pages/man1/toe.1) · [All commands](README.md)
