<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/resize.1. Do not edit it by hand. -->

# resize

Query the terminal and print its dimensions for a shell.

Compared with **xterm 398**, the version in Debian 13, in all of its [6 test cases](../../userland/resize/suite).

## Usage

```
resize [-c | -u] [-s [ROWS COLS]]
```

Ask the terminal for its dimensions and print shell assignments for LINES and COLUMNS. Running resize alone leaves the calling shell's variables unchanged.

## Options

- **`-s`**\
  Use the window size query. With two numbers, first ask for ROWS lines and COLS columns. The terminal decides whether to accept the request.

- **`-u`**\
  Print commands for a Bourne-style shell.

- **`-c`**\
  Print commands for a C-style shell.

## Related

[stty(1)](stty.md)

[Manual page](../../userland/man/pages/man1/resize.1) · [All commands](README.md)
