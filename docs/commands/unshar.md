<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/unshar.1. Do not edit it by hand. -->

# unshar

Unpack shell archives, such as those in mail.

Compared with **GNU Sharutils 4.15.2**, the version in Debian 13, in all of its [25 test cases](../../userland/unshar/suite).

## Examples

Unpack a script that came by mail, in a directory of its own. The mail can have more after it.

```sh
mkdir new
unshar -d new -e saved-mail
```

## Usage

```
unshar [option]... [file]...
```

`unshar` finds the shell archive in each *file*, and gives it to sh(1) on standard input. Lines before the archive, such as a mail header, are skipped. Without *file*, or when it is `-`, the text comes from standard input. The name of each file that has an archive is printed.

An archive starts at the first line that starts, after any blanks, with `#` or `:`, or with one of the words `echo`, `if`, `cat`, and `sed`. It also starts after a line that has the words "cut" and "here", or "tear" and "here", in that order, and both in small letters or both in capitals. A line of C, such as #include or the start of a comment, ends the search of that *file*.

An archive is a program, and it runs with your permissions. Read one from a stranger before unpacking it. `unshar` runs nothing but `/bin/sh`.

## Options

- **`-d`**, **`--directory=dir`**\
  Unpack in *dir*, which must exist.

- **`-c`**, **`--overwrite`**, **`-f`**, **`--force`**\
  Pass `-c` to the archive, which has the archives of [shar(1)](shar.md) overwrite files that exist.

- **`-E`**, **`--split-at=mark`**\
  End an archive with the first line that starts with *mark*, and look for another after it. Otherwise, an archive goes on to the end of the *file*.

- **`-e`**, **`--exit-0`**\
  The same as `--split-at="exit 0"`. Most archives end with that line, so this unpacks a mail folder that has several.

- **`-D`**, **`--debug`**\
  Have the shell show each command that it runs.

- **`-h`**, **`--help`**\
  Show usage.

- **`-v`**, **`--version`**\
  Show the version.

## Exit status

- **`0`**\
  Each *file* was read. One without an archive is reported, and an archive can fail, with this status too.

- **`1`**\
  An option is wrong.

- **`2`**\
  The shell could not be run.

- **`4`**\
  The directory for `-d` cannot be used.

- **`66`**\
  A *file* could not be read. The others were unpacked.

## Notes

The options that save and load settings are not provided.

## Related

[shar(1)](shar.md), sh(1), [uudecode(1)](uudecode.md)

[Manual page](../../userland/man/pages/man1/unshar.1) · [All commands](README.md)
