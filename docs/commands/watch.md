<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/watch.1. Do not edit it by hand. -->

# watch

Refresh a terminal with successive command results.

Compared with **procps 4.0.4**, the version in Debian 13, in 11 of its [12 test cases](../../userland/watch/suite).

## Examples

Show the memory every 3 seconds, and mark what changes.

```sh
watch -d -n 3 free -h
```

## Usage

```
watch [OPTION]... COMMAND [ARG]...
```

Show the first screen of output every two seconds. Press space for an immediate run or q to leave.

## Options

- **`-n SECONDS`**, **`-p`**, **`-r`**\
  Set a new interval, measure from the start of each run or retain the deadline on resize.

- **`-d`**, **`--differences[=permanent]`**\
  Highlight changed cells, optionally keeping the marks.

- **`-g`**, **`-q COUNT`**\
  Stop on a visible change or after COUNT unchanged updates.

- **`-b`**, **`-e`**\
  Ring on failure or wait for a key after failure and quit.

- **`-c`**, **`-C`**, **`-t`**, **`-w`**\
  Interpret color sequences, disable color, hide the title or clip long lines.

- **`-x`**\
  Run the argument vector directly without shell processing.

## Related

[top(1)](top.md)

[Manual page](../../userland/man/pages/man1/watch.1) · [All commands](README.md)
