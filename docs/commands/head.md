<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/head.1. Do not edit it by hand. -->

# head

Read the beginning of a file or stream.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [21 test cases](../../userland/head/suite).

## Examples

Print all but the last two lines.

```sh
head -n -2 notes
```

Print the first five lines of each file.

```sh
head -n 5 *.txt
```

Print the first line, and count the lines after it.

```
(head -n 1; wc -l) < table.csv
```

## Usage

```
head [OPTION]... [FILE]...
```

Print ten lines from each input unless given a count. A dash or no file selects standard input.

What follows the lines or bytes in a file is left for the next program that reads the same input. A pipe is read 8 KiB at a time for `-n`, so the rest of the last 8 KiB is gone.

## Options

- **`-n N`**, **`-c N`**\
  Count lines or bytes. A negative N withholds that many from the end, so `-n` `-2` drops the final two lines. Then a file is read up to the end that it has when head opens it, and each line of a pipe is written as soon as enough lines follow it.

- **`-z`**, **`--zero-terminated`**\
  Count NUL-delimited records instead of lines.

- **`-q`**, **`--silent`**, **`-v`**\
  Hide file headings or request them even for one file.

## Related

[tail(1)](tail.md)

[Manual page](../../userland/man/pages/man1/head.1) · [All commands](README.md)
