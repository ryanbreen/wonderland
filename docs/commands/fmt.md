<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fmt.1. Do not edit it by hand. -->

# fmt

Fill lines of prose.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [35 test cases](../../userland/fmt/suite).

## Examples

Fill the paragraphs of a text to 72 columns.

```sh
fmt -w 72 letter.txt
```

## Usage

```
fmt [OPTION]... [FILE]...
```

Read files in order. A dash or an empty file list selects standard input. Keep blank lines, indentation, and spacing between words. Start a new paragraph when the indentation changes. A word too long for a line stays intact. A carriage return, a form feed, or a vertical tab starts a new word, so a line can break before it.

Line breaks are chosen for up to 998 words, or 5000 bytes of them, at a time. Of a longer paragraph, the first lines are printed when that much is read, and the breaks of the others are chosen again with the text that follows. A word of more than 5000 bytes stays in one piece. When `-c` or `-t` meets such a paragraph, the lines printed first are indented to the end of the word where the reading stopped, and what follows is a new paragraph, as in the original. With `-p`, a line with more than 8 MiB of leading blanks is copied unchanged.

## Options

- **`-w N`**, **`--width=N`**\
  Set the line limit. The default is 75. `-N` alone also sets the width, but only as the first argument.

- **`-g N`**, **`--goal=N`**\
  Aim for N columns. With only a goal, allow ten more columns for the width.

- **`-p TEXT`**, **`--prefix=TEXT`**\
  Reflow lines that have TEXT following any initial blanks. Restore the prefix on each output line. Spaces before TEXT are the least indentation of such a line, and spaces after it the least room before the first word. Other lines keep their breaks and their text, and the blanks before it become tabs once the file has shown a tab.

- **`-u`**, **`--uniform-spacing`**\
  Leave one space between words and two between sentences.

- **`-s`**, **`--split-only`**\
  Keep existing line breaks while wrapping long lines.

- **`-c`**, **`--crown-margin`**\
  Keep the initial margin and use the second input margin for later lines.

- **`-t`**, **`--tagged-paragraph`**\
  Use crown margins. If the first two margins match, treat the first line separately. With `-s`, both `-c` and `-t` have no effect, and with `-c`, `-t` has none.

- **`--help`**, **`--version`**\
  Show usage or the release.

[Manual page](../../userland/man/pages/man1/fmt.1) · [All commands](README.md)
