<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/sdiff.1. Do not edit it by hand. -->

# sdiff

Display two files in parallel and optionally merge their changes.

Compared with **GNU Diffutils 3.10**, the version in Debian 13, in 33 of its [34 test cases](../../userland/sdiff/suite).

## Usage

```
sdiff [OPTION]... LEFT RIGHT
```

A folder beside a file stands for its file of the same name. Two folders are compared one pair of files after the other, by diff.

With an output file, which two folders cannot have, type l or r at each prompt to copy the left or right change. Type s to hide common lines, v to show them, or q to quit. Use e followed by l, r, or b to edit a side or both sides in EDITOR, d to edit both with a line above each that names its file and its lines, or nothing to start with an empty file. Any other answer lists these on standard error. An answer needs the newline that ends it. EDITOR is the name of one program, without arguments. Exit status is 1 for differences and 2 for trouble.

## Options

- **`-w`**, **`--width N`**\
  Set the combined display width, normally 130 columns.

- **`-l`**, **`--left-column`**\
  Show matching text on the left only.

- **`-s`**, **`--suppress-common-lines`**\
  Hide unchanged lines.

- **`-o`**, **`--output FILE`**\
  Prompt for changes and write the result to FILE. Neither input can be standard input, which has the answers. FILE cannot be one of the inputs, which the original empties before it reads them. Where the inputs are the same binary file, FILE gets a copy of it, and stays empty with the original. Where they are two binary files that differ, there is nothing to merge, and the exit status is 1. A new FILE is empty then, and one that was there keeps its text. The original empties it.

- **`-i`**, **`--ignore-case`**\
  Disregard differences in letter case.

- **`-b`**, **`--ignore-space-change`**\
  Treat runs of whitespace alike.

- **`-W`**, **`--ignore-all-space`**\
  Ignore whitespace in comparisons, also with `-b`.

- **`-Z`**, **`--ignore-trailing-space`**\
  Ignore whitespace at line ends.

- **`-d`**, **`--minimal`**\
  Seek a shortest edit script.

- **`-H`**, **`--speed-large-files`**\
  Ask for a fast comparison of large files with many small changes. The comparison is as fast without it, so it changes nothing.

- **`-a`**, **`--text`**\
  Compare binary data as lines.

- **`--diff-program=PROGRAM`**\
  Compare the files with PROGRAM, which must take the options of diff. Without `-o`, it is run with `-y` in place of sdiff, and its output is printed as it is. With `-o`, sdiff reads the plain list of changes from it, and shows them itself. In place of a pipe or another file that can be read only once, PROGRAM then gets a temporary copy. A list that does not fit the files is refused.

[Manual page](../../userland/man/pages/man1/sdiff.1) · [All commands](README.md)
