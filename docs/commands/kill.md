<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/kill.1. Do not edit it by hand. -->

# kill

Send a signal by process ID or list signals.

Compared with **procps 4.0.4**, the version in Debian 13, in all of its [16 test cases](../../userland/kill/suite).

> [!NOTE]
> **Limits:** A number for `-q` must fit in 32 bits, where the original cuts a longer one. macOS cannot send a number with a signal, so `-q` fails there. A real-time signal is RTMIN, RTMIN+N, or its number. On Linux, RTMIN is 34. The lists of `-l` and `-L` leave these signals out, as those of the original do.

## Examples

Print the number of a signal.

```sh
kill -l TERM
```

Ask a process to end.

```sh
kill 1234
```

## Usage

```
kill [-s SIGNAL | -SIGNAL] [-q NUMBER] PID...
```

Send TERM unless another signal is chosen. Use `--` to separate options from a negative operand. Signal zero checks whether delivery is permitted without sending a signal.

## Options

- **`-s SIGNAL`**, **`--signal SIGNAL`**\
  Use a number or a signal name. The SIG prefix is optional. A leading dash on a signal also selects it.

- **`-q NUMBER`**, **`--queue NUMBER`**\
  Send the number along with the signal. A handler that asks for the details of a signal reads it there, as sigqueue(3) describes.

- **`-l [SIGNAL]`**, **`--list[=SIGNAL]`**, **`-L`**, **`--table`**\
  List names or translate between numbers and names. Use `-L` for a numbered table.

## Related

[pgrep(1)](pgrep.md), [pkill(1)](pkill.md)

[Manual page](../../userland/man/pages/man1/kill.1) · [All commands](README.md)
