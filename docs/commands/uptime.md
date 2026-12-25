<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/uptime.1. Do not edit it by hand. -->

# uptime

Show running time and system load.

Compared with **procps 4.0.4**, the version in Debian 13, in 2 of its [3 test cases](../../userland/uptime/suite).

## Examples

Print when the system started.

```sh
uptime -s
```

## Usage

```
uptime [-p | -s]
```

With no option print the clock, elapsed time since boot and load information. The number of users is that of the sessions of [w(1)](w.md), which says where they come from.

## Options

- **`-p`**, **`--pretty`**\
  Describe just the elapsed duration.

- **`-s`**, **`--since`**\
  Print the date and time of the boot instead.

## Environment

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. Its decimal mark is that of the load averages. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers are those of the C locale.

## Related

[date(1)](date.md), [top(1)](top.md), [w(1)](w.md)

[Manual page](../../userland/man/pages/man1/uptime.1) · [All commands](README.md)
