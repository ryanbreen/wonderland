<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/stty.1. Do not edit it by hand. -->

# stty

Inspect or change terminal settings.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 72 of its [73 test cases](../../userland/stty/suite).

## Examples

Print the lines and columns of the terminal.

```sh
stty size
```

Set them.

```sh
stty rows 30 cols 100
```

Repair a terminal that behaves strangely.

```sh
stty sane
```

## Usage

```
stty [-F DEVICE] [-a | -g | SETTING ...]
```

With no settings, show the speed and settings that differ from the defaults. Use `-F` to select a device instead of standard input.

## Options

- **`-a`**\
  Include control characters, speeds and flags.

- **`-g`**\
  Print one argument that restores this configuration.

- **`size`**\
  Print the row count followed by the column count. Set them with rows N and cols N.

- **`raw`**\
  Deliver individual bytes with most line processing turned off. Use `-echo` to stop the terminal from printing the keys as well.

- **`sane`**\
  Restore settings suitable for typing shell commands.

[Manual page](../../userland/man/pages/man1/stty.1) · [All commands](README.md)
