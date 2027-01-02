<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pr.1. Do not edit it by hand. -->

# pr

Arrange text in pages or columns.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [57 test cases](../../userland/pr/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
pr [OPTION]... [FILE]...
```

Print each input in order. Read standard input for a dash or no operands. By default each page has a date, a title, and a page number. The date comes from the input file's modification time, or from the current clock when reading standard input or merging files.

Lines are printed as they are read, so neither a long line nor a long page has to fit in memory. Columns that run down the page are the exception: pr holds the visible part of one page of them. It stops with an error if that takes more than 16 MiB.

## Options

- **`-h TEXT`**\
  Set the page title in place of the file name.

- **`-D FORMAT`**\
  Format the date using [date(1)](date.md) conversions.

- **`-l N`**\
  Allow N lines per page, including five lines at each margin. The default is 66. At ten lines or fewer both margins disappear.

- **`-d`**\
  Leave an empty line after each line.

- **`-o N`**\
  Start every line N columns to the right.

- **`-t`**\
  Omit the margins and keep input form feeds. Use `-T` to drop form feeds too.

- **`-F`**\
  End each formatted page with a form feed instead of blank lines.

- **`--pages=FIRST[:LAST]`**, **`+FIRST[:LAST]`**\
  Print only the pages from FIRST to LAST, or to the last page.

- **`-n[SEP[DIGITS]]`**\
  Prefix lines with a decimal number. The defaults are a tab separator and a five-digit field. Use `-N` N to number the first line that is printed with N, which can be negative.

- **`-COLUMNS`**\
  Fill that many columns down each page. For example, `-3` uses three columns. Add `-a` to fill rows across the page. Tabs of the input become spaces, unless a tab separates the columns. With `-b` nothing changes, because the columns of a last page that is not full always have about the same height.

- **`-e[CHAR[N]]`**\
  Turn each tab, or each CHAR, into spaces up to a stop every N columns. The usual stop is 8.

- **`-i[CHAR[N]]`**\
  Write a tab, or CHAR, in place of blanks that reach a stop every N columns.

- **`-m`**\
  Print files side by side, sharing one line number per row. Dashes given more than once take turns reading lines from standard input.

- **`-s[STRING]`**\
  Put STRING, or a tab, between columns and let them take the room they need. With `-w` the columns keep their width.

- **`-S[STRING]`**\
  Put STRING between columns that keep their width. Without STRING they touch.

- **`-J`**\
  Let full lines run on, without cutting or aligning columns.

- **`-c`**, **`-v`**\
  Show control characters as `^X`, and other bytes that are not printable ASCII in octal, such as \\303. With `-v` control characters are in octal too.

- **`-w N`**\
  Use width N for headings and columns. The default is 72. One column, as with `-1`, is cut only where `-w` or `-W` is given. Use `-W` N to limit a single column too. A `-w` after it takes that limit away, but not the width.

- **`-r`**\
  Suppress messages for inputs that cannot be opened.

## Limits

In every locale pr counts the columns that UTF-8 text takes on a terminal. The pr of GNU Coreutils 9.7 gives the bytes of characters outside ASCII no width, so its columns do not line up after such text.

With both `-J` and `-n`, a tab follows each number. The GNU program can write spaces there from the second column on.

With both `-m` and `-n`, a row has one number. The GNU program prints a second one in a row where the last line of a file has no newline.

## Environment

- **`LC_ALL`**, **`LC_TIME`**, **`LANG`**\
  The first one that is not empty names the locale, and its language is that of the date of the header, if the format of `-D` has names. Under C, POSIX, or a locale that is not installed, they are in English. [locale(1)](locale.md) says where the files of a locale are.

[Manual page](../../userland/man/pages/man1/pr.1) · [All commands](README.md)
