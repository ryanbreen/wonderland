<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/dumpkeys.1. Do not edit it by hand. -->

# dumpkeys

Inspect the text console keyboard map.

Compared with **kbd 2.7.1**, the version in Debian 13, in 1 of its [3 test cases](../../userland/dumpkeys/suite).

**Where it works:** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

## Usage

```
dumpkeys [-C DEVICE] [-ilnf] [-k | -t | -d]
```

Write the current key assignments to standard output. A key can have different meanings with Shift, Control or other modifiers held.

## Options

- **`-l`**\
  List the symbols and actions available for writing a map.

- **`-i`**\
  Summarize the keyboard tables.

- **`-n`**\
  Show numeric action codes. Breenix assigns these numbers locally. Use the symbolic names when sharing a map.

- **`-f`**\
  Expand the table to include the modifier combinations.

- **`-k`**\
  Write only the key assignments.

- **`-t`**\
  Write only the function strings.

- **`-d`**\
  Write only the compose entries.

## Notes

The keymap tables hold Breenix's own action codes, so dumpkeys reads and writes them on Breenix only; on Linux it reports the request as unsupported, and macOS has no console. When no console can be found it prints "Couldn't get a file descriptor referring to the console." and exits 1; a `-C` device that is not a console is named instead, as "Couldn't open" followed by the device.

## Exit status

0 on success, 1 when a request failed, and 64 when an option or an argument is wrong.

## Related

[loadkeys(1)](loadkeys.md), [kbd\_mode(1)](kbd_mode.md)

[Manual page](../../userland/man/pages/man1/dumpkeys.1) · [All commands](README.md)
