<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/info.1. Do not edit it by hand. -->

# info

Read manuals in the Info format.

Compared with **GNU Texinfo 7.1.1**, the version in Debian 13, in all of its [97 test cases](../../userland/info/suite).

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Keys](#keys) · [Variables](#variables) · [Key files](#key-files) · [Environment](#environment) · [Files](#files) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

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
  Go to *node*. With more than one of these options, each node is printed, or shown in a window of its own.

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

- **`-v`**, **`--variable=name=value`**\
  Give a variable a value; see [Variables](#variables). This counts more than what a file of keys says.

- **`--init-file=file`**\
  Read keys and variables from *file* and not from `~/.infokey`.

- **`--strict-node-location`**\
  Accepted. Nodes are always taken from where the manual's table says.

- **`-h`**, **`--help`**\
  Show usage.

- **`--version`**\
  Show the version.

## Keys

`H` shows all of the keys in a window, and closes it again. The ones for each day are:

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
  Follow a menu entry or a cross reference, or go to a node, by name. TAB completes the name, and TAB again shows all that there are. No name takes the entry or reference on the line of the cursor, which the question shows in parentheses.

- **`1 to 9`**, **`0`**\
  Follow that entry in the menu, or the last one.

- **`C-s`**, **`C-r`**\
  Search forward or back for a regular expression while you type it. Each letter moves to the first match of what is there. The same keys again go to the next match or the one before, or look for the text of the last search when nothing is typed. DEL takes a letter back, C-g goes back to the last text that has a match, or to where the search started, and RET ends it at the match.

- **`/`**, **`?`**, **`}`**, **`{`**\
  Search the manual for a regular expression, forward or back, and go to the next or previous match. Capital and small letters are the same unless the expression has a capital. A search goes on around the end of the manual, and says so.

- **`i`**, **`,`**\
  Find an entry in the index, and the next one. Entries that are the text come first, then those that start with it, and then those that have it in another place or with other capital letters. No text opens the index.

- **`M-/`**, **`M-}`**, **`M-{`**\
  Search this node and all that its menus lead to, and go to the next or previous match.

- **`C-x 2`**, **`C-x o`**, **`C-x 0`**, **`C-x 1`**\
  Make two windows of this one, go to the next window, close this one, or close all others. Each window has a node of its own, and goes back through its own nodes. C-x ^ gives this window a line of the next one, or as many as the count says, and C-x t gives each window the same number of lines. M-C-v moves the next window forward by a screen.

- **`M-C-f`**\
  Show the footnotes of this node in a window, or close it.

- **`C-x w`**\
  Cut the long lines in this window, or fold them again.

- **`C-x C-b`**, **`C-x C-f`**\
  Show a menu of the nodes that you have seen, or the whole file of a manual.

- **`M-x`**\
  Run a command by its name, with a count too. TAB twice shows all names. `describe-key` and `describe-command` tell what a key or a command does, `where-is` tells the key of a command, `set-variable` and `describe-variable` are for the variables, `print-node` prints this node, `visit-menu` shows each node of the menu in a window, `index-apropos` looks in the indices of all manuals, and `man` shows a manual page.

- **`C-u number`**, **`M-number`**\
  Do the next move that many times: by a line, a character, a word, a node with ] or \[, or a link with TAB. The keys that move by a screen move by that many lines, and \< and > go to the node with that number. A minus sign goes the other way, and C-u without a number is 4. With `--vi-keys`, a number by itself does this. Such a move goes to at most as many nodes as the manual has, and C-g ends it. After it, `l` goes to the last node that it passed.

- **`=`**\
  Show the manual's file and the line of the cursor.

- **`q`**\
  Close this window, or quit when there is no other. C-x C-c quits with all of them.

## Variables

`--variable`, a file of keys, or `M-x set-variable` gives them a value. Each is here with what it can be, and what it is at first. A style is a list of these, with commas between them: the colors black, red, green, yellow, blue, magenta, cyan, white, and nocolor; the same with bg before them for the background; and underline, standout, bold, blink, and regular.

- **`active-link-style (style; bold)`**\
  How the entry or reference looks that RET follows.

- **`automatic-footnotes (On or Off; Off)`**\
  Show the footnotes of each node in a window of their own.

- **`automatic-tiling (On or Off; Off)`**\
  Give all windows the same number of lines when one opens or closes.

- **`cursor-movement-scrolls (On or Off; On)`**\
  Go on to other nodes when the cursor moves past an end of this one.

- **`errors-ring-bell (On or Off; On)`**\
  Ring the bell when a key cannot do its work.

- **`follow-strategy (remain or path; remain)`**\
  Look for another manual beside the one that names it first, or only in the directories of INFOPATH.

- **`hide-note-references (On or Off; Off)`**\
  Leave out the marks of menu entries and references, and the names of their nodes.

- **`highlight-searches (On or Off; On)`**\
  Mark the matches of the last search.

- **`infopath-no-defaults (On or Off; Off)`**\
  Never look in the usual directories.

- **`key-time (number; 100)`**\
  How many thousandths of a second the parts of a key can be apart, which is also how long ESC waits to be a key of its own.

- **`link-style (style; underline)`**\
  How entries and references look.

- **`match-style (style; standout)`**\
  How matches look.

- **`min-search-length (number; 1)`**\
  How many characters a search needs.

- **`mouse (Off or normal-tracking; Off)`**\
  Move the window with the wheel of the mouse.

- **`nodeline (no, pointers, or print; pointers)`**\
  What to show of the first line of a node: nothing, its pointers, or all of it.

- **`scroll-behavior (Continuous, Next Only, or Page Only; Continuous)`**\
  Where a screen past the end of a node leads: to the next node in the order of the manual, to the one that Next names, or nowhere.

- **`scroll-last-node (Stop or Top; Stop)`**\
  What comes after the last node.

- **`scroll-step (number; 1)`**\
  How many lines the window moves when the cursor leaves it. With 0, the cursor's line is then in the middle.

- **`search-skip-screen (On or Off; Off)`**\
  Go on with a search behind what is on the screen.

- **`show-index-match (On or Off; On)`**\
  Show in an index entry which part of it was looked for.

- **`visible-bell (On or Off; Off)`**\
  Flash the screen in place of the bell.

`gc-compressed-files` and `ISO-Latin` are accepted, and change nothing.

## Key files

`~/.infokey` can have keys and variables of your own. Each line is one key or one variable, and one that starts with `#` is a comment, but for these, which start a section: `#info` for the keys while you read, which is also the first section without this line; `#echo-area` for those in an answer; and `#var` for variables, as `name=value` without blanks around the sign. `#stop` in one of the first two turns the usual keys off, so that only those in the file count.

A key is one or more characters without blanks between them, then a blank, and the name of a command that `M-x` knows, or `invalid` to turn the key off. The first line for a key counts. A control character is `^x`, and these stand for other keys: `\e` for ESC, `\n` for RET, `\t` for TAB, `\b` for backspace, `\mx` for M-*x*, and `\ku`, `\kd`, `\kl`, `\kr`, `\kU`, `\kD`, `\kh`, `\ke`, and `\kx` for the arrows up, down, left, and right, PageUp, PageDown, Home, End, and Delete. A \\ before any other character stands for that character. A line that is wrong is reported, and the others count.

```
#info
^xq    quit
\mz    history-node
\kr    next-node
#var
link-style=blue
scroll-behavior=Page Only
```

## Environment

- **`INFO_PRINT_COMMAND`**\
  The command that `print-node` gives a node to, `lpr` without it. A > and the name of a file writes the node to that file.

- **`INFOPATH`**\
  A list of directories with manuals, with colons between them. An empty name in the list, or no `INFOPATH`, stands for the usual directories.

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  The first of them that is set names the locale. In the C locale, which is also the one without any, a manual that names UTF-8 as its coding is written in ASCII: curly quotes as straight ones, some letters and signs in other forms, and each byte of the others as a question mark.

## Files

- **`~/.infokey`**\
  Keys and variables; see [Key files](#key-files).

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

A count before } or { changes nothing. These options are refused: `-R`, `--raw-escapes`, `--no-raw-escapes`, `--show-malformed-multibytes`, `-x`, `--debug`, `--speech-friendly`, and `--dribble` and `--restore`, which save the keys of a session and type them again.

The text of a manual is taken as UTF-8, whatever other coding it names. All files of a manual can have 64 MiB together, and a larger one is refused.

## Related

[man(1)](man.md), [less(1)](less.md)

[Manual page](../../userland/man/pages/man1/info.1) · [All commands](README.md)
