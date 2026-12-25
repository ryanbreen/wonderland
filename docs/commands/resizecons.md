<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/resizecons.8. Do not edit it by hand. -->

# resizecons

Change the size of the virtual consoles.

Compared with **kbd 2.7.1**, the version in Debian 13, in all of its [7 test cases](../../userland/resizecons/suite).

## Usage

```
resizecons colsxrows
resizecons cols rows
resizecons -lines rows
```

resizecons gives the virtual consoles *cols* columns and *rows* rows, or with `-lines`, *rows* rows and the columns they have now, which it asks the console that is standard input for. Without a console to ask, the columns are 0, and resizecons reports "invalid columns number 0" as kbd's resizecons does. After `-lines`, *rows* is one of 25, 28, 30, 34, 36, 40, 44, 50, and 60. Each number is read as atoi(3) reads it, and the size is split at the first x.

On Breenix the kernel draws the consoles itself, so the `VT_RESIZE` request of ioctl\_vt(2), sent on the console that is standard input, resizes them and tells their programs. Root is needed.

Elsewhere `VT_RESIZE` changes only the kernel's idea of the size, and the video card has to be programmed to match from a videomode file named *cols*x*rows*, written earlier by restoretextmode(8). Given a size, resizecons looks for that file in the current directory, as kbd's resizecons does, and reports "cannot find videomode file" when it is missing; with `-lines` the size is the columns the console has and *rows*. It does not program video cards, so when the file is there it reports that it cannot and leaves the consoles unchanged.

## Options

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

## Exit status

0 when the consoles were resized, and 1 otherwise, including for a command line resizecons cannot read, which it reports with its usage.

## Notes

kbd's resizecons names itself twice in its messages, as in "resizecons: resizecons: invalid columns number 0"; resizecons here keeps those words. kbd 2.7.1's `-lines` reported an invalid column count of 0 whenever it was observed, which resizecons matches only when it finds no console.

## Related

[setfont(8)](setfont.md), [stty(1)](stty.md)

[Manual page](../../userland/man/pages/man8/resizecons.8) · [All commands](README.md)
