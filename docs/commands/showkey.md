<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/showkey.1. Do not edit it by hand. -->

# showkey

Display keyboard events or character codes.

Compared with **kbd 2.7.1**, the version in Debian 13, in 4 of its [7 test cases](../../userland/showkey/suite).

## Usage

```
showkey [-k | -s | -a] [-t SECONDS]
```

Press and release a key to inspect the input reaching the terminal. Key and scan reporting reads the first of standard input, `/dev/tty`, and `/dev/tty0` that is a text console, and ends after ten idle seconds, or as `-t` says. In character mode, type `Ctrl-D` to finish.

## Options

- **`-s`**\
  Display scan codes. Use this when the keyboard sends an unfamiliar key.

- **`-k`**\
  Display key codes and distinguish presses from releases. Compare the numbers with the assignments from dumpkeys.

- **`-a`**\
  Display numeric values for the characters typed after translation: each byte's decimal, octal, and hexadecimal values on one line. This mode reads any terminal on standard input and leaves the keyboard mode alone, so it needs no console.

- **`-t`**, **`--timeout SECONDS`**\
  End key and scan reporting after so many idle seconds. With 0 it goes on until a signal ends it. Character mode takes the option too, and does not use it.

## Notes

On Linux, showkey sets the same keyboard modes. macOS has no console keyboard. When no console can be found, `-k` and `-s` print "Couldn't get a file descriptor referring to the console." and exit 1.

When standard input is not a terminal, `-a` reports that it cannot read or restore the terminal settings, shows the bytes it reads up to `Ctrl-D` or the end of input, and exits 0. Linux names the reason "Inappropriate ioctl for device"; macOS answers "No such device" for `/dev/null`.

## Exit status

0 on success, 1 when a request failed, and 64 when an option or an argument is wrong.

## Related

[dumpkeys(1)](dumpkeys.md), [setkeycodes(8)](setkeycodes.md)

[Manual page](../../userland/man/pages/man1/showkey.1) · [All commands](README.md)
