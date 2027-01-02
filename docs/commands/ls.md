<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ls.1. Do not edit it by hand. -->

# ls

List files and directory contents.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 101 of its [103 test cases](../../userland/ls/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Unreadable files](#unreadable-files) · [Environment](#environment) · [Limits](#limits) · [Related](#related)

## Examples

Show everything about each file, hidden ones too, with sizes that are easy to read, and directories first.

```sh
ls -lhA --group-directories-first
```

Show the files that changed last at the end.

```sh
ls -ltr
```

Show the largest files first, with one name in each line.

```sh
ls -1S
```

## Usage

```
ls [OPTION]... [FILE]...
```

On a terminal the listing uses columns. Redirect it to get one name per line.

With no operand list the working directory. Use `-d` for the directory entry itself or `-R` to visit its children recursively.

## Options

- **`-a`**, **`-A`**, **`-B`**, **`-I GLOB`**\
  Include hidden names with `-a` or leave out . and .. with `-A`. Skip backup names with `-B` and matching names with `-I`.

- **`-l`**, **`-n`**, **`-g`**, **`-o`**\
  Show permissions, links, owner, group, size and time. A + after the permissions marks a file with an access control list; see [getfacl(1)](getfacl.md). Use `-n` for numeric IDs, `-g` to omit owners or `-o` to omit groups.

- **`-1`**, **`-C`**, **`-x`**, **`-m`**\
  Use lines, columns, rows or a comma list. Set width with `-w` and tab spacing with `-T`.

- **`-t`**, **`-S`**, **`-v`**, **`-X`**, **`-U`**\
  Order by time, size, version, suffix or directory order. Reverse with `-r`. Use `--group-directories-first` to put directories first.

- **`-u`**, **`-c`**, **`--time-style=STYLE`**\
  Select access or change time in place of modification time. Use `--full-time` for detailed timestamps.

- **`-i`**, **`-s`**, **`-h`**, **`-k`**\
  Show inode numbers or allocated blocks. Choose scaled binary units, KiB blocks, decimal `--si` units, or `--block-size=SIZE`. `-k` has no effect with another option that sets the unit.

- **`-H`**, **`-L`**\
  Follow links on the command line or throughout the listing.

- **`-F`**, **`-p`**, **`--color[=WHEN]`**\
  Mark file kinds with `-F` or just directories with `-p`. Color uses `LS_COLORS`. Use auto to restrict it to a terminal.

- **`-b`**, **`-N`**, **`-Q`**, **`-q`**\
  Escape special bytes, print literally, double quote names or mask control characters. Use `--zero` for NUL separators.

- **`-D`**, **`--hyperlink[=WHEN]`**, **`-Z`**\
  Write editor offsets, include terminal links or show a question mark for the security context.

- **`-f`**, **`--hide=GLOB`**\
  Use `-f` for unsorted output including dot entries. `--hide` skips matches unless `-a` or `-A` is active.

- **`--sort=KEY`**, **`--time=WORD`**\
  Sort by name, size, time, version, extension, width or none. Choose access, change, birth, or modification time with atime, ctime, birth, or mtime. Without `-l` and without another order, `--time` sorts by that time too.

- **`--format=STYLE`**, **`--author`**, **`-G`**\
  Choose vertical, horizontal, commas, long or single-column output. In long listings `--author` repeats the owner and `-G` hides the group.

- **`--indicator-style=STYLE`**, **`--classify[=WHEN]`**\
  Choose none, slash, file-type or classify. `--file-type` omits the executable marker. `--classify` can limit markers to terminal output.

- **`--quoting-style=STYLE`**, **`--show-control-chars`**\
  Set name quoting explicitly or cancel masking of control bytes. The styles are literal, shell, shell-always, shell-escape, shell-escape-always, c, c-maybe, escape, locale, and clocale. c-maybe puts a name in double quotes only where a character needs an escape. `QUOTING_STYLE` sets the style when no option does.

- **`--dereference-command-line-symlink-to-dir`**\
  Follow a directory link named as an operand without following links found below it.

## Unreadable files

A name in a directory that cannot be looked at, such as a link that leads nowhere under `-L`, is reported and listed all the same, with ? for every field that is not known, and the exit status is 1. A listing of names alone needs no look at the files, and reports nothing.

## Environment

- **`COLUMNS`**, **`TABSIZE`**\
  The width of a line where no `-w` says it and standard output is no terminal, and the space between tab stops without `-T`. They are read as `-w` and `-T` are: in decimal, in octal after 0, or in hexadecimal after 0x. A width of 0, or one that is too large for the system, is no limit, and a tab size of 0 uses spaces alone. A value that is no number is ignored with a warning if the listing has a use for it.

- **`LS_COLORS`**\
  The colors by kind and name, as [dircolors(1)](dircolors.md) writes them. The key `ca` gives a file with capabilities a color. A kind that ls does not know, or a value that it cannot read, is a warning, and there are no colors.

- **`LC_ALL`**, **`LC_COLLATE`**, **`LANG`**\
  The first one that is not empty names the locale whose order names have, also with `-X`. In that of a language, such as `en_US.UTF-8`, they come as a, B, c. In C, POSIX, and C.UTF-8 the bytes decide, so capital letters come before small ones and accented letters after both: B, a, c. The locale also says what is in a range in a pattern of `-I` or `--hide`, as in [find(1)](find.md).

- **`LC_ALL`**, **`LC_TIME`**, **`LANG`**\
  The first one that is not empty names the locale, and its language is that of the names of months and days in a long listing. The form of a date is that of the language too, where a translation of it is installed. LANGUAGE can name another language for the form, but not for the names. Under C and POSIX, and if any variable names a locale that is not installed, dates are as in English. [locale(1)](locale.md) says where the files of a locale are.

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. A decimal mark in a size of `-h` is that of the locale. `--block-size='1` also puts its marks between groups of digits. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers are those of the C locale.

- **`LC_ALL`**, **`LC_MESSAGES`**, **`LANG`**, **`LANGUAGE`**\
  The first of `LC_ALL`, `LC_MESSAGES`, and LANG that is not empty names the language of messages and of `--help`. LANGUAGE can then name several, as in de:fr, and they are tried in turn. Messages are in English in C, POSIX, C.UTF-8, and English, and where no translation is installed. `--version` and this page are always in English.

## Limits

Outside Linux, sorting in the order of a language needs a file of its own. [sort(1)](sort.md) says where the order of a language comes from on each system. Without its file, the bytes decide in every locale.

Names are read as UTF-8 in every locale but C and POSIX, where each byte that is not in ASCII is one that does not print. Other character sets have no part in the quotes and the columns.

Where names with control characters or invalid bytes are written as they are, as to a pipe, `-C`, `-x`, `-m`, and `--sort=width` count the columns of their other characters. The GNU program counts none at all for such a name.

The offsets of `-D` are those of the names in what is written, also with `--color` and `--hyperlink`. Those of the GNU program leave the bytes of colors and links out. `-D` with `--zero` is an error.

An owner or a group whose name cannot be found is shown as its number. [id(1)](id.md) says which sources of names there are on Linux.

On macOS, the + stands for a list of macOS's own kind, which [getfacl(1)](getfacl.md) does not read. The system's own `/bin/ls` `-le` shows it, and puts an @ where a file has extended attributes, which this ls does not mark. [getfattr(1)](getfattr.md) lists them with `-m` `-`.

## Related

[dir(1)](dir.md), [vdir(1)](vdir.md), [stat(1)](stat.md), [dircolors(1)](dircolors.md)

[Manual page](../../userland/man/pages/man1/ls.1) · [All commands](README.md)
