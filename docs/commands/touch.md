<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/touch.1. Do not edit it by hand. -->

# touch

Set access and modification times.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 17 of its [18 test cases](../../userland/touch/suite).

> [!NOTE]
> **Limits:** A T after a date starts the time, so `-d` 20250601T12:00 is noon. The original does that only after a date of the form 2025-06-01, and takes the T for a military time zone otherwise. A count with a sign can end in ago right after a number, as in 2024-01-10 16 +2 days ago, which the original refuses.

## Examples

Give a file the same times as another one.

```sh
touch -r source copy
```

## Usage

```
touch [OPTION]... FILE...
```

Use the current time and create missing files by default. A dash selects standard output.

## Options

- **`-a`**, **`-m`**, **`--time=WORD`**\
  Change only access time or only modification time. Both flags together select both times.

- **`-d WHEN`**, **`-r FILE`**\
  Parse a date or relative interval. With a reference file use its corresponding timestamps as starting points.

- **`-t TIME`**\
  Read local time as \[\[CC]YY]MMDDhhmm\[.ss].

- **`-c`**, **`-h`**\
  Skip missing files with `-c`. Use `-h` to change a symbolic link itself without creating it. The older `-f` flag has no effect.

## Related

[date(1)](date.md), [stat(1)](stat.md)

[Manual page](../../userland/man/pages/man1/touch.1) · [All commands](README.md)
