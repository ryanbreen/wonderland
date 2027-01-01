<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/zdump.8. Do not edit it by hand. -->

# zdump

Display local times and zone changes.

Compared with **GNU C Library 2.41**, the version in Debian 13, in all of its [6 test cases](../../userland/zdump/suite).

## Usage

```
zdump [-i|-v|-V] [-c [first,]last] [-t [start,]end] [zone...]
```

Print the current local date and time for each zone. A name can identify a TZif file or a POSIX time zone expression. Use a dash to read a TZif file from standard input.

## Options

- **`-i`**\
  List intervals with tab separators. The first row gives the initial offset and the remaining rows start with the local date and time after each change. Offsets are positive east of Greenwich. An extra 1 marks daylight saving time.

- **`-V`**\
  For each change show the preceding second and the first second of the new interval in universal and local time. For a zone with leap records, both clocks include the correction. An inserted leap second ends the preceding interval at second 60.

- **`-v`**\
  Also show clock and calendar limits.

- **`-c [first,]last`**\
  Select changes at or after the start of year first and before the start of year last, using the Gregorian calendar and universal time. The default years are `-500` and 2500.

- **`-t [start,]end`**\
  Select changes by seconds from the epoch. The start is inclusive and the end is exclusive. When both ranges are present, use their intersection.

- **`--help`**, **`--version`**\
  Show usage or version information and exit.

## Environment

`TZDIR` specifies the directory for relative zone names. The default is `/usr/share/zoneinfo`.

## Notes

A zone may say only that it has daylight saving time, and not when, as `TZ=EST5EDT` does. Its changes are then those of the file posixrules, at the same local time. Without that file they are those of New York since 2007.

## Related

[tzselect(1)](tzselect.md), [zic(8)](zic.md)

[Manual page](../../userland/man/pages/man8/zdump.8) · [All commands](README.md)
