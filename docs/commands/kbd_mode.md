<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/kbd_mode.1. Do not edit it by hand. -->

# kbd\_mode

Inspect or select how the console reports keys.

Compared with **kbd 2.7.1**, the version in Debian 13, in 3 of its [9 test cases](../../userland/kbd_mode/suite).

## Usage

```
kbd_mode [-C DEVICE] [-f] [-a | -u | -k | -s | -d]
```

Without an option, report the current keyboard mode. A program reading individual key events may need a different mode from a shell.

## Options

- **`-a`**\
  Translate keys to single-byte characters.

- **`-u`**\
  Translate keys to Unicode and deliver the text as UTF-8.

- **`-k`**\
  Report key codes for presses and releases.

- **`-s`**\
  Report scan codes before character translation.

- **`-d`**\
  Disable keyboard input.

- **`-f`**\
  Permit switching to key codes, scan codes, or disabled input. The original asks for this option to leave those modes, and enters them without it.

- **`-C DEVICE`**\
  Operate on this console.

Without `-C`, use the first of standard input, `/dev/tty`, and `/dev/tty0` that is a console. Key codes, scan codes, and disabled input make a console unusable for typing, so for those only standard input will do. The original also changes the console on the screen when standard input is another file.

A shell expecting text cannot interpret a stream of key codes. Arrange to restore text mode before changing a working console.

## Notes

On Linux, `kbd_mode` sends the same keyboard mode requests to the kernel. macOS has no console keyboard. When no console can be found it prints "Couldn't get a file descriptor referring to the console." and exits 1; a `-C` device that is not a console is named instead, as "Couldn't open" followed by the device.

## Exit status

0 on success, 1 when a request failed, and 64 when an option or an argument is wrong.

## Related

[showkey(1)](showkey.md)

[Manual page](../../userland/man/pages/man1/kbd_mode.1) · [All commands](README.md)
