<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/kbdrate.8. Do not edit it by hand. -->

# kbdrate

Report or set the keyboard's repeat rate and delay.

Compared with **kbd 2.7.1**, the version in Debian 13, in all of its [6 test cases](../../userland/kbdrate/suite).

## Usage

```
kbdrate [-r rate] [-d delay] [-p] [-s]
```

kbdrate sets how soon a held key starts to repeat and how fast it repeats on the console that is standard input. It reports the old delay and period, sets the new ones, and reports the result. Without `-r` or `-d` it sets 10.9 characters a second after 250 milliseconds.

## Options

- **`-r`**, **`--rate=rate`**\
  Repeat *rate* characters a second. The console takes the period between repeats, 1000 divided by *rate* milliseconds.

- **`-d`**, **`--delay=delay`**\
  Start repeating after *delay* milliseconds.

- **`-p`**, **`--print`**\
  Report the current rate, delay, and period, and change nothing.

- **`-s`**, **`--silent`**\
  Do not report the new setting.

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

## Exit status

0 on success, 1 when the setting cannot be read or changed, and 64 for an option kbdrate does not know, reported with the usage summary.

## Notes

kbdrate uses the KDKBDREP request; setting a rate needs root. When standard input is not a console, `-p` prints "Not supported" and exits 1. Without `-p`, kbd's kbdrate then programs the keyboard controller through `/dev/port`. kbdrate here opens `/dev/port` the same way, so a host without it reports `"Cannot open /dev/port"`, but it does not program the controller.

## Related

[setleds(1)](setleds.md), [kbd\_mode(1)](kbd_mode.md)

[Manual page](../../userland/man/pages/man8/kbdrate.8) · [All commands](README.md)
