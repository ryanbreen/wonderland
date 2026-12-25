<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/tzselect.8. Do not edit it by hand. -->

# tzselect

Choose a time zone for the TZ variable.

Compared with **GNU C Library 2.41**, the version in Debian 13, in 1 of its [3 test cases](../../userland/tzselect/suite).

## Usage

```
tzselect [-c coordinates] [-n count]
```

Choose a continent, a country if needed, and a region by number. The first menu also accepts coordinates or a TZ value. Confirm the result to print it to standard output. The menus use standard error and read answers from standard input.

## Options

- **`-c coordinates`**\
  Rank locations by distance from the given point. Write the signed latitude and longitude together. For example, +4815+01622 means 48 degrees 15 minutes north and 16 degrees 22 minutes east. Decimal degrees and degrees with minutes and seconds are also accepted.

- **`-n count`**\
  Offer up to this many nearby locations. The default is ten.

- **`--help`**, **`--version`**\
  Print a synopsis or the program version.

## Files

The TZDIR environment variable selects the directory containing iso3166.tab, zone1970.tab or zone.tab, and the compiled zone files. The default directory is `/usr/share/zoneinfo`.

## Exit status

Zero means a selection was confirmed. An error or end of input returns one.

## Related

[zdump(8)](zdump.md), [zic(8)](zic.md)

[Manual page](../../userland/man/pages/man8/tzselect.8) · [All commands](README.md)
