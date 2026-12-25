<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/openvt.1. Do not edit it by hand. -->

# openvt

Start a program on a spare virtual terminal.

Not compared with an original yet. It has [6 test cases](../../userland/openvt/suite).

## Examples

Run a shell on a free virtual terminal, show it, and come back when it ends.

```sh
openvt -s -w -- /bin/bsh
```

## Usage

```
openvt [-c N] [-eflsuvw] [--] [COMMAND [ARG ...]]
```

Find a free text terminal and connect the command's input, output and diagnostics to it. Use `--` before the command to separate its options from those of openvt. Commands without a slash use PATH. With no command, run the program named by SHELL.

## Options

- **`-c N`**, **`--console=N`**\
  Request terminal N instead of selecting a free one automatically.

- **`-f`**, **`--force`**\
  Permit a terminal that is already open. An existing session keeps control of it.

- **`-e`**, **`--exec`**\
  Replace this process. This excludes the wait option.

- **`-l`**, **`--login`**\
  Start the command with a dash before its name in argument zero.

- **`-u`**, **`--user`**\
  As root, start a login shell through su for the owner of the displayed terminal. This requires a non-root account with a live process controlled by that terminal. Use only in a trusted setting. Omit the command, the terminal number and the login option.

- **`-v`**, **`--verbose`**\
  Report the selected device on standard error.

- **`-s`**, **`--switch`**\
  Show the new terminal on the display.

- **`-w`**, **`--wait`**\
  Wait for the program to exit. With `-s`, return to the previous terminal on completion. Return the child's exit status.

- **`-h`**, **`--help`**, **`-V`**, **`--version`**\
  Print usage or the version and exit.

## Notes

On Linux, openvt sends the same virtual terminal requests to the kernel. macOS has no virtual terminals, so openvt finds no console there. When no console can be found it prints "Couldn't get a file descriptor referring to the console." and exits 1; a `-C` device that is not a console is named instead, as "Couldn't open" followed by the device.

## Related

[deallocvt(1)](deallocvt.md)

[Manual page](../../userland/man/pages/man1/openvt.1) · [All commands](README.md)
