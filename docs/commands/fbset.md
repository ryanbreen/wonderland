<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fbset.1. Do not edit it by hand. -->

# fbset

Inspect or select a console display mode.

Compared with **fbset 2.1**, the version in Debian 13, in 2 of its [8 test cases](../../userland/fbset/suite).

> [!NOTE]
> **What's missing:** Changing the screen's mode or timings, except on Breenix, where it selects whole modes.

## Examples

Show what the framebuffer is, and its mode.

```sh
fbset -i
```

Show how many lines and columns of text it has.

```sh
stty size
```

## Usage

```
fbset [-i] [-s] [-x] [-db FILE] [-fb DEVICE] [MODE]
```

Show the current display settings or request a named mode. Select a mode offered by the display device while the text console owns the screen. A change in resolution can also change the terminal grid. Use a WIDTHxHEIGHT name reported by `-i` or a name in `/etc/fb.modes`.

## Options

- **`-i`**\
  Include information about the frame buffer device.

- **`-s`**\
  Show the current mode.

- **`-db FILE`**\
  Look up mode names in FILE. The visible and virtual dimensions must agree and the depth must be 32.

- **`-fb DEVICE`**\
  Report this frame buffer device. Off Breenix the default is `/dev/fb0`.

- **`-x`**\
  Print an X Modeline using the named entry's timing fields. Without timings, print an X Modes entry for the selected resolution. The GPU reports dimensions and scale only.

Breenix selects whole modes. Individual timing adjustments are unavailable.

## Notes

Off Breenix, fbset reports the frame buffer device named by `-fb`, or `/dev/fb0`, and refuses to select a mode. It names the device it could not open, as "open" followed by the device and the error, or the request a device refused, as `"ioctl FBIOGET_VSCREENINFO:"` followed by the error, and exits 1.

[Manual page](../../userland/man/pages/man1/fbset.1) · [All commands](README.md)
