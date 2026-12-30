<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lsb_release.1. Do not edit it by hand. -->

# lsb\_release

Show which system this is.

Compared with **lsb-release 12.1**, the version in Debian 13, in all of its [7 test cases](../../userland/lsb_release/suite).

> [!NOTE]
> **Differences:** In the original, `--version` is `-v`.

## Examples

```sh
lsb_release -a
lsb_release -cs
```

## Usage

```
lsb_release [OPTION]...
```

Print what `/etc/os-release` says about the system, or `/usr/lib/os-release` if there is no such file. A value that the file does not have is n/a. Without an option, nothing is printed.

## Options

- **`-i`**, **`--id`**\
  The name of the distributor, which is ID with a capital.

- **`-d`**, **`--description`**\
  The name of the system, `PRETTY_NAME`.

- **`-r`**, **`--release`**\
  Its version, `VERSION_ID`.

- **`-c`**, **`--codename`**\
  The name of its version, `VERSION_CODENAME`.

- **`-a`**, **`--all`**\
  All of them.

- **`-s`**, **`--short`**\
  The values without their names.

- **`-v`**\
  The modules of the Linux Standard Base that the system has. There are none, and nothing is printed.

- **`-h`**, **`--help`**, **`--version`**\
  Show the options, or the version of this command.

## Exit status

0, or 2 for a wrong command line.

## Related

[uname(1)](uname.md), [hostnamectl(1)](hostnamectl.md)

[Manual page](../../userland/man/pages/man1/lsb_release.1) · [All commands](README.md)
