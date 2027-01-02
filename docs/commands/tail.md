<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tail.1. Do not edit it by hand. -->

# tail

Read the end of a file and follow new data.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [44 test cases](../../userland/tail/suite).

## Examples

Show the last 20 lines and then each new one, also when the log is replaced.

```sh
tail -n 20 -F events.log
```

## Usage

```
tail [OPTION]... [FILE]...
```

Print the last ten lines of each input by default. A dash or no file selects standard input.

## Options

- **`-n N`**, **`-c N`**, **`-z`**\
  Count lines or bytes. A leading + starts at position N counting from one. The last number counts, and once one had a +, those after it are positions too, as in the original. With a number of 0 nothing is read, unless `-f` follows the file. A file is read up to the end that it has when tail opens it, also as the standard input, so a log can get its own last lines. The original does that only for the last lines or bytes: with a + such a log can grow until the disk is full. Use `-z` for NUL-delimited records.

- **`-f`**, **`--follow[=descriptor|name]`**\
  Keep reading the open file or track its name through replacement. `-F` follows the name with `--retry` so a missing file can reappear, also after a folder had its name. Without `--retry` such a name is given up. A warning says when `--retry` has no effect.

- **`-s SECONDS`**, **`--max-unchanged-stats=N`**\
  Set the polling interval and the number of quiet polls before rechecking a name. Where the system tells nothing, that is also how long a replaced file goes unnoticed.

- **`--pid=PID`**\
  End following when the writer exits. A warning says when nothing is followed.

- **`-q`**, **`--silent`**, **`-v`**\
  Suppress headings or print one for every file.

On Linux and Breenix, the system tells tail of new data, and of a name that comes, goes, or moves, so that it writes at once. It still looks at each interval, and with ---disable-inotify, or elsewhere, only then. ---presume-input-pipe is accepted: tail knows a pipe by itself.

## Environment

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. The seconds of `-s` can have its decimal mark or a point. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers are those of the C locale.

## Related

[head(1)](head.md)

[Manual page](../../userland/man/pages/man1/tail.1) · [All commands](README.md)
