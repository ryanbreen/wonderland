<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/sleep.1. Do not edit it by hand. -->

# sleep

Pause for the sum of several durations.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [9 test cases](../../userland/sleep/suite).

## Examples

Wait for a minute and a half second.

```sh
sleep 1m 0.5s
```

## Usage

```
sleep NUMBER[UNIT]...
```

Supply one or more nonnegative durations. Fractions are allowed. A bare number counts seconds. The suffixes s, m, h and d select seconds, minutes, hours and days. An unknown unit fails the command.

## Environment

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. A time can have its decimal mark or a point. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers are those of the C locale.

## Related

[timeout(1)](timeout.md)

[Manual page](../../userland/man/pages/man1/sleep.1) · [All commands](README.md)
