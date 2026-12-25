<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ptx.1. Do not edit it by hand. -->

# ptx

Display a sorted index of words in context.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [18 test cases](../../userland/ptx/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
ptx [OPTION]... [FILE]...
ptx -G [OPTION]... [INPUT [OUTPUT]]
```

Index each keyword with text from the surrounding sentence. Equal keywords retain their input order. A dash or no input names selects standard input.

## Options

- **`-A`**\
  Show the file and line number of each occurrence.

- **`-r`**\
  Use the first field on each line as a reference and index the remaining fields by line. With `-A`, discard this field and show automatic references.

- **`-G`**\
  Use whitespace-delimited keywords, one line per context, and roff output. A second operand names the output file and replaces its contents.

- **`-W EXPR`**\
  Use matches of EXPR as keywords instead of runs of letters.

- **`-S EXPR`**\
  End contexts at matches of EXPR. An empty expression keeps each file together.

- **`-f`**\
  Ignore ASCII case when sorting.

- **`-w WIDTH`**\
  Set the output width. The default is 72, or 100 with `-t`.

- **`-g GAP`**\
  Leave GAP spaces between fields. The default is three.

- **`-F MARK`**\
  Indicate omitted context with MARK in place of a slash.

- **`-R`**\
  Put references on the right.

- **`-O`**\
  Write roff macro calls. Use `-M` NAME to select a macro other than xx.

- **`-T`**\
  Write TeX macro calls, whose five fields hold the text that wraps from the right, the text before the keyword, the keyword, the text after it, and the text that wraps from the left. A sixth holds the reference. The characters \$ % & # `_` { } and the backslash are written as TeX needs them, and no mark shows where context is missing.

- **`-b FILE`**\
  Take the characters in FILE as the ends of keywords, and any run of others as a keyword. A newline counts when the file holds one. With `-G`, blanks and newlines always end a keyword. `-W` makes this option useless.

- **`-i FILE`**\
  Leave out the keywords in FILE, which has one on each line. With `-f`, case does not matter.

- **`-o FILE`**\
  Keep only the keywords in FILE, less those of `-i`.

## Limits

GNU ptx stops with a message about its own pattern where a sentence is nothing but the mark that ends it, as on a line that holds only a period after another such line, and at an empty line under `-r`. This program indexes the rest. Under `-r` it reads every line by itself, while GNU ptx takes the line after one that holds only a reference as part of it. GNU ptx may also list equal keywords of different files in another order than that of the files. Letters outside ASCII are part of a keyword here in every locale, and widths count the columns that UTF-8 text takes on a terminal. GNU ptx counts each byte of such a letter as a column, and finds no keyword in a word that has only such letters.

[Manual page](../../userland/man/pages/man1/ptx.1) · [All commands](README.md)
