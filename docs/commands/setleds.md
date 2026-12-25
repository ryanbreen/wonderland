<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/setleds.1. Do not edit it by hand. -->

# setleds

Report or change the console's NumLock, CapsLock, and ScrollLock.

Compared with **kbd 2.7.1**, the version in Debian 13, in all of its [5 test cases](../../userland/setleds/suite).

## Usage

```
setleds [-v] [-L] [-D] [-F] [{+|-}num] [{+|-}caps] [{+|-}scroll]
```

setleds acts on the console that is standard input. Without a setting it reports the console's default flags, its current flags, and its lights. +num, +caps, and +scroll set a lock, and `-num`, `-caps`, and `-scroll` clear it.

A console keeps two sets of lock flags: the current flags, which decide how keys are read, and the defaults, which a keyboard reset restores. Its lights normally follow the current flags.

## Options

- **`-F`**, **`--flags`**\
  Change the current flags. This is what a setting does when no mode is named. With no setting, report the current flags.

- **`-D`**, **`--default`**\
  Change the current flags and the defaults. With no setting, report the defaults.

- **`-L`**, **`--leds`**\
  Change only the lights, leaving the flags as they are. With no setting, report the lights and let them follow the flags again.

- **`-v`**, **`--verbose`**\
  Report the old and the new settings after a change.

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

## Exit status

0 on success, 64 for an argument setleds does not know (reported as "Unrecognized argument" with the usage summary), and 71 when the console refuses a request.

## Notes

setleds uses the KDGKBLED, KDSKBLED, KDGETLED, and KDSETLED requests of ioctl\_kd(2). When standard input is not a console, setleds prints "Unable to read keyboard flags" with the reason and exits 71.

Breenix serves the lights (KDGETLED and KDSETLED) but not yet the lock flags (KDGKBLED and KDSKBLED). There, setleds `-L` with or without settings works; the other forms report "Breenix does not provide KDGKBLED yet" and exit 71.

## Related

[kbd\_mode(1)](kbd_mode.md), [setterm(1)](setterm.md)

[Manual page](../../userland/man/pages/man1/setleds.1) · [All commands](README.md)
