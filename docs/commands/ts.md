<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ts.1. Do not edit it by hand. -->

# ts

Prefix each input line with a timestamp.

Compared with **moreutils 0.69**, the version in Debian 13, in all of its [3 test cases](../../userland/ts/suite).

> [!NOTE]
> **Limits:** A letter outside ASCII in a name of a day or month is written as the locale has it. The original writes it in ISO 8859-1, whatever the character set of the locale is.
>
> %% is a percent sign wherever it stands. The original puts microseconds into %%.S.

## Examples

Put the time before each line of a build.

```
make 2>&1 | ts '%H:%M:%S'
```

## Usage

```
ts [OPTION]... [FORMAT]
```

FORMAT uses strftime conversions. The default is %b %d %H:%M:%S in local time, or %H:%M:%S for elapsed time. Use %.S, %.T, or %.s for microseconds. The first interval begins at startup.

## Options

- **`-s`**, **`--since`**\
  Measure time from startup.

- **`-i`**, **`--increment`**\
  Measure time since the preceding line.

- **`-m`**, **`--monotonic`**\
  Use the monotonic clock.

## Environment

- **`LC_ALL`**, **`LC_TIME`**, **`LANG`**\
  The first one that is not empty names the locale, and its language is that of the names and formats of the time. Under C, POSIX, or a locale that is not installed, they are in English. [locale(1)](locale.md) says where the files of a locale are.

[Manual page](../../userland/man/pages/man1/ts.1) · [All commands](README.md)
