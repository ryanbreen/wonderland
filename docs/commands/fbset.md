<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fbset.1. Do not edit it by hand. -->

# fbset

Show and change the settings of a frame buffer device.

Compared with **fbset 2.1**, the version in Debian 13, in 3 of its [9 test cases](../../userland/fbset/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: only whole modes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Files](#files) · [The file of modes](#the-file-of-modes) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

Show the size of the console's screen, and what drives it.

```sh
fbset -i
```

Keep the settings as a mode for `/etc/fb.modes`.

```sh
fbset -s
```

Ask whether the screen could have 16 bits for each pixel.

```sh
fbset --test -depth 16
```

Change to a mode in a file, and show what came of it.

```sh
fbset -db modes -s 1024x768-60
```

Drop the lines in memory that the screen does not show.

```sh
fbset -match
```

## Usage

```
fbset [OPTION...] [MODE]
```

Show how many pixels a frame buffer device has, how deep they are, and the timings of its video signal, or change them. The device is the screen of a console without a desktop.

*MODE* is the name of a mode in `/etc/fb.modes`. The options change its settings, or those in use if there is no *MODE*. Showing them and changing them both take a device that you may read, which is for root and the group video.

A mode is shown as `/etc/fb.modes` writes it, so that you can add it to that file. The line that starts with # gives the clock and the two frequencies that follow from the timings. The file may have each name only once, so change it if it is taken.

The kernel's driver decides what it accepts. It may round a number, and most of the drivers for today's graphics cards keep one size and refuse any other.

## Options

Each option is a word of its own: `-si` is not `-s -i`. A number is decimal, octal with a leading 0, or hexadecimal with 0x. *BOOL* is true or false. Yes, on, high, and 1 are true, and no, off, low, and 0 are false.

### General

- **`-s`**, **`--show`**\
  Show the settings, also after a change.

- **`-i`**, **`--info`**\
  Show the settings and what the device is: its name, its memory, and its kind of pixels and hardware.

- **`-x`**, **`--xfree86`**\
  Show the settings in the form that an X server reads in its configuration.

- **`-v`**, **`--verbose`**\
  Say what is done.

- **`--test`**\
  Change nothing, and ask the driver whether it would accept the settings. The status is 1 if not. `-s` shows what the driver would make of them.

- **`-a`**, **`--all`**\
  Change each console on the device, not only the one that is shown.

- **`-fb DEVICE`**\
  Use this device, not `/dev/fb0`.

- **`-db FILE`**\
  Read the modes in *FILE*, not in `/etc/fb.modes`.

- **`-h`**, **`--help`**\
  Show the options.

- **`-V`**, **`--version`**\
  Show the version.

### Size and pixels

- **`-xres N`**, **`-yres N`**\
  The size that is shown, in pixels.

- **`-vxres N`**, **`-vyres N`**\
  The size of the whole picture in memory, which may be larger.

- **`-depth N`**\
  The bits of each pixel.

- **`-g`**, **`--geometry XRES YRES VXRES VYRES DEPTH`**\
  All five.

- **`-match`**\
  Make the picture in memory as high as the one that is shown.

- **`-rgba R,G,B,A`**\
  How many bits red, green, blue, and transparency have, such as 5,6,5,0. A slash and the number of the first bit may follow each, as in 5/11,6/5,5/0,0/0.

- **`-grayscale BOOL`**\
  Gray, and no colors.

- **`-nonstd N`**\
  Another form of pixels, with a number that the driver gives it.

- **`-accel BOOL`**\
  Whether the hardware helps to draw text.

### Timings

- **`-pixclock N`**\
  How long a pixel takes, in picoseconds.

- **`-left N`**, **`-right N`**, **`-upper N`**, **`-lower N`**\
  The margins between the picture and the sync signal, in pixels and in lines.

- **`-hslen N`**, **`-vslen N`**\
  How long the horizontal sync signal is, in pixels, and the vertical one, in lines.

- **`-t`**, **`--timings PIXCLOCK LEFT RIGHT UPPER LOWER HSLEN VSLEN`**\
  All seven.

- **`-hsync BOOL`**, **`-vsync BOOL`**, **`-csync BOOL`**\
  Whether the horizontal, the vertical, and the composite sync signals are high.

- **`-gsync BOOL`**, **`-extsync BOOL`**, **`-bcast BOOL`**\
  Whether the sync is on green, whether it comes from outside, and whether the timings are those of broadcasts.

- **`-sync N`**\
  More sync flags, whose numbers the driver gives.

- **`-laced BOOL`**\
  Draw every other line in turn.

- **`-double BOOL`**\
  Draw each line twice.

- **`-move left|right|up|down`**\
  Move the picture on the screen: one margin gives what the other one gets.

- **`-step N`**\
  How far `-move` goes. Without it, 8 pixels or 2 lines.

## Limits

- macOS and FreeBSD have no frame buffer device of Linux's kind, so fbset does nothing there.
- Breenix's display is its GPU's, which offers whole modes with 32 bits for each pixel. `fbset -i` lists their sizes, such as 1280x800, and *MODE* is one of those or a mode in the file with such a size. There is no device for `-fb`. A program with the screen for itself keeps its mode, so change it from the text console. There, `-v` and `-a` are refused, and so is every option that changes a size, a pixel, or a timing, and `--test`. `-x` needs a mode's timings from the file, and without them it names only the size.

## Files

- **`/dev/fb0`**\
  The first frame buffer device.

- **`/etc/fb.modes`**\
  The modes. Wonderland does not install this file. Debian's fbset package brings one with 39 modes. Without it, on Linux, *MODE* needs `-db` and a file of your own.

## The file of modes

```
mode "640x480-60"
    geometry 640 480 640 480 8
    timings 39722 48 16 33 10 96 2
    accel false
endmode
```

Each mode has its name, and then the numbers in the order of `-g` and `-t`. After those there may be hsync, vsync, csync, and gsync, which are low or high, extsync, bcast, laced, double, accel, and grayscale, which are true or false, sync and nonstd with a number, and rgba. Without a line, accel is true, and the others are low, false, or 0. A comment starts with #.

## Exit status

0 if everything was done. Otherwise, 1.

## Notes

Some things differ from the original fbset on purpose:

- `--test` never changes anything. With `-a`, the original does.
- A file of modes may hold each line that `-s` shows. If accel is off, a line says so. The original leaves it out, and turns accel on when it reads the mode. A number may be below 0, and gsync may be true or false. The original shows those itself, and then cannot read the file. And rgba keeps the first digit of the first number, which the original loses.
- Each wrong word on the command line is an error, not only the last one given to an option.
- `-V` shows the version and stops. The original then shows the settings too.
- The status is 1 if the output cannot be written.

A line that lacks a value, or that has two modes, shows the options, with status 0.

## Related

[setfont(8)](setfont.md), [stty(1)](stty.md)

[Manual page](../../userland/man/pages/man1/fbset.1) · [All commands](README.md)
