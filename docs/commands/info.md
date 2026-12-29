<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/info.1. Do not edit it by hand. -->

# info

Read manuals in the Info format.

Compared with **GNU Texinfo 7.1.1**, the version in Debian 13, in all of its [77 test cases](../../userland/info/suite).

> [!NOTE]
> **What's missing:** More than one window, searching as you type, repeat counts, and settings files.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Keys](#keys) · [Environment](#environment) · [Files](#files) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

Read the manual of tar.

```sh
info tar
```

Read one chapter of the manual of sed.

```sh
info -n Invoking\ sed sed | less
```

Save a whole manual as text.

```sh
info --subnodes -o tar.txt tar
```

Go to what the index of the manual of coreutils has for "sort field".

```sh
info --index-search="sort field" coreutils
```

Look for a subject in the indices of all manuals.

```sh
info -k "exit status"
```

## Usage

```
info [option]... [word]...
```

`info` shows a manual in the Info format, in which a manual is a tree of nodes with menus and cross references.

The first *word* names a manual: an entry in the menu of manuals, the name of a manual's file without its suffix, or a path that has a slash. It can also be `(manual)node`. Each other *word* is an entry in the menu of the node before it. Capital and small letters are the same, and the start of an entry is enough. One *word* after the manual can also be an entry of its index. A whole entry, there in the same letters, comes before the start of one in the menu. Without *word*, `info` shows the menu of manuals.

On a terminal, `info` lets you read the manual with the keys below. Otherwise, it prints the node and all of the nodes in its menus.

On a terminal, a first *word* that is no manual shows the manual pages with that name, as [man(1)](man.md) prints them, in the file `*manpages*`. The names of other pages in them, such as [ls(1)](ls.md), are links to those pages.

## Options

### Choosing a manual and a node

- **`-f`**, **`--file=manual`**\
  Read *manual*, a name or a path, without looking in the menu of manuals. Each *word* is then a menu entry.

- **`-n`**, **`--node=node`**\
  Go to *node*. With more than one of these options, each node is printed, or a menu of them is shown.

- **`-O`**, **`--show-options`**, **`--usage`**\
  Go to the node on the options of the program that the last *word* names. That is the node *name* `invocation` or `Invoking` *name*, and then the one that its menu has under such a name or under one that starts with Options, for as long as there is one. A manual without any opens at its first node. With `--all`, only the manuals that have one are used, when any does.

- **`--index-search=text`**\
  On a terminal, go to the place that the index entry for *text* names, as the key `i` does. The index is that of the manual that the words or `--node` lead to. Otherwise this changes nothing, and the manual is printed.

- **`-a`**, **`--all`**\
  Use every manual with the name, and not only the first. The words, and the options that choose a node, are followed in each, and the manuals that do not have the node are left out. On a terminal, the manual pages with the name are there too.

- **`-d`**, **`--directory=dir`**\
  Look for manuals in *dir* before the directories in `INFOPATH`.

### Output

- **`-o`**, **`--output=file`**\
  Write the node to *file*, or to standard output when it is `-`. The nodes in its menus are not written.

- **`--subnodes`**\
  With `-o`, write the nodes in the menus too.

- **`-w`**, **`--where`**, **`--location`**\
  Print the name of the manual's file, or `*manpages*` when there are only manual pages with the name. Nothing is printed when there is neither.

- **`-k`**, **`--apropos=text`**\
  Print the entries that have *text* in the indices of all of the manuals.

### Other options

- **`--vi-keys`**\
  Use keys like those of [vi(1)](vi.md) and [less(1)](less.md).

- **`--strict-node-location`**\
  Accepted. Nodes are always taken from where the manual's table says.

- **`-h`**, **`--help`**\
  Show usage.

- **`--version`**\
  Show the version.

## Keys

`H` shows all of the keys, and `l` goes back from there. The ones for each day are:

- **`SPC`**, **`DEL`**\
  Forward or back one screen, and on to the next node or the one before.

- **`n`**, **`p`**, **`u`**\
  The next and previous nodes, and the one above. `U` is `u` too.

- **`]`**, **`[`**\
  The next and previous nodes in the order of the manual.

- **`t`**, **`d`**, **`l`**\
  The top node, the menu of manuals, and back to the node before. `T` and `L` are the same as `t` and `l`.

- **`TAB`**, **`RET`**\
  Go to the next menu entry or cross reference, and follow it.

- **`m`**, **`f`**, **`g`**\
  Follow a menu entry or a cross reference, or go to a node, by name. TAB completes the name. No name takes the entry or reference on the line of the cursor, which the question shows in parentheses.

- **`1 to 9`**, **`0`**\
  Follow that entry in the menu, or the last one.

- **`C-s`**, **`C-r`**\
  Search forward or back for a regular expression while you type it. Each letter moves to the first match of what is there. The same keys again go to the next match or the one before, or look for the text of the last search when nothing is typed. DEL takes a letter back, C-g goes back to the last text that has a match, or to where the search started, and RET ends it at the match.

- **`/`**, **`?`**, **`}`**, **`{`**\
  Search the manual for a regular expression, forward or back, and go to the next or previous match. Capital and small letters are the same unless the expression has a capital. A search goes on around the end of the manual, and says so.

- **`i`**, **`,`**\
  Find an entry in the index, and the next one. Entries that are the text come first, then those that start with it, and then those that have it in another place or with other capital letters. No text opens the index.

- **`C-u number`**, **`M-number`**\
  Do the next move that many times: by a line, a character, a word, a node with ] or \[, or a link with TAB. The keys that move by a screen move by that many lines, and \< and > go to the node with that number. A minus sign goes the other way, and C-u without a number is 4. With `--vi-keys`, a number by itself does this. Such a move goes to at most as many nodes as the manual has, and C-g ends it. After it, `l` goes to the last node that it passed.

- **`=`**\
  Show the manual's file and the line of the cursor.

- **`q`**\
  Quit.

## Environment

- **`INFOPATH`**\
  A list of directories with manuals, with colons between them. An empty name in the list, or no `INFOPATH`, stands for the usual directories.

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  The first of them that is set names the locale. In the C locale, which is also the one without any, a manual that names UTF-8 as its coding is written in ASCII: curly quotes as straight ones, some letters and signs in other forms, and each byte of the others as a question mark.

## Files

- **`dir`**\
  The menu of manuals in each directory. On a terminal, they are shown as one.

- **`name.info`**, **`name.info-1`**\
  A manual, and its parts. Each can be compressed by [gzip(1)](gzip.md), [bzip2(1)](bzip2.md), [xz(1)](xz.md), or [zstd(1)](zstd.md).

## Exit status

- **`0`**\
  The manual was shown or printed. A node in parentheses that the manual lacks, and an output file that cannot be written, are reported with this status too.

- **`1`**\
  The manual, the node, or the menu entry was not found, or an option is wrong.

## Notes

Files that set keys and variables, sessions that are saved and restored, more than one window, and commands by name (M-x) are not provided. A count before } or { changes nothing. The options `-v`, `-x`, `-R`, `--raw-escapes`, `--no-raw-escapes`, `--show-malformed-multibytes`, `--debug`, `--dribble`, `--init-file`, and `--restore` are refused. A manual page is not shown in place of a missing manual; use [man(1)](man.md).

The text of a manual is taken as UTF-8, whatever other coding it names. All files of a manual can have 64 MiB together, and a larger one is refused.

## Related

[man(1)](man.md), [less(1)](less.md)

[Manual page](../../userland/man/pages/man1/info.1) · [All commands](README.md)
