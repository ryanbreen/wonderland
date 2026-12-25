<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/loadkeys.1. Do not edit it by hand. -->

# loadkeys

Select a keyboard map for the text console.

Compared with **kbd 2.7.1**, the version in Debian 13, in 1 of its [11 test cases](../../userland/loadkeys/suite).

**Where it works:** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **Limits:** XKB conversion needs libxkbcommon. Binary BusyBox keymaps are unsupported.

## Examples

Check a map before loading it.

```sh
loadkeys -p uk
loadkeys uk
```

## Usage

```
loadkeys [-C DEVICE] [-cspqt] [-d | MAP ...]
```

Change the translation from key codes and modifiers to characters or console actions. This affects the text console. The desktop uses a separate keyboard layout. Select us, uk, de, fr or dvorak by name, or supply paths to text maps. A dash or no map reads standard input. The entire input is parsed before any changes are made. Assignments use the Breenix action numbers listed by dumpkeys.

## Options

- **`-C DEVICE`**\
  Use the specified console for keyboard requests.

- **`-c`**\
  Clear the compose table even when no compose entries were supplied.

- **`-s`**\
  Clear function strings that are absent from the map.

- **`-t`**\
  Write the parsed map to standard output without installing it.

- **`-d`**\
  Load the built-in US layout.

- **`-p`**\
  Parse the map without installing it.

- **`-q`**\
  Suppress routine progress messages.

## Notes

The keymap tables hold Breenix's own action codes, so loadkeys reads and writes them on Breenix only; on Linux it reports the request as unsupported, and macOS has no console. When no console can be found it prints "Couldn't get a file descriptor referring to the console." and exits 1; a `-C` device that is not a console is named instead, as "Couldn't open" followed by the device.

## Exit status

0 on success, 1 when a request failed, and 64 when an option or an argument is wrong.

## Related

[dumpkeys(1)](dumpkeys.md), [showkey(1)](showkey.md)

[Manual page](../../userland/man/pages/man1/loadkeys.1) · [All commands](README.md)
