<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tzselect.1. Do not edit it by hand. -->

# tzselect

Choose a time zone for the TZ variable.

Compared with **GNU C Library 2.41**, the version in Debian 13, in all of its [9 test cases](../../userland/tzselect/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Environment](#environment) · [Files](#files) · [Exit status](#exit-status) · [Related](#related)

## Examples

Offer the three places nearest to Paris:

```sh
tzselect -c +4852+00220 -n 3
```

Show the date in a zone that you choose:

```
TZ=$(tzselect) date
```

## Usage

```
tzselect [-c coordinates] [-n count]
```

Find the value of the TZ variable for a place by answering questions. Answer each with the number of a choice. An empty answer shows the choices again. The first question has the continents and oceans, and four other ways:

- **`coord`**\
  Enter a point, and choose from the places near it.

- **`TZ`**\
  Enter a value such as AEST-10 or CET-1CEST,M3.5.0,M10.5.0/3. It needs a name and an offset. The name of a zone is no such value.

- **`time`**\
  Choose the time that your clock shows, and then a country with that time.

- **`now`**\
  The same without the countries, for a zone that is right from now on. The time of files from earlier years can be wrong in it.

A country with more than one time zone brings a list of its regions. At the end tzselect shows the value and the time in it, and asks whether they are right. `No` starts again. After `Yes` the value goes to the standard output. If that is a terminal, a line for the login file of your shell comes first.

The menus use the standard error, and the answers come from the standard input.

## Options

- **`-c coordinates`**\
  Rank locations by distance from the given point. Write the signed latitude and longitude together. For example, +4815+01622 means 48 degrees 15 minutes north and 16 degrees 22 minutes east. Decimal degrees and degrees with minutes and seconds are also accepted. Up to three digits are degrees, two more are minutes, and another two are seconds, so +48.5+2.3 and +4852+0220 are points too.

- **`-n count`**\
  Offer up to this many nearby locations. The default is ten.

- **`--help`**, **`--version`**\
  Print a synopsis or the program version.

## Limits

The nearest places come in the order of their true distance. In the original the order is only roughly that.

A point or a count that makes no sense is an error, where the original takes what it can of it. A point needs both signs, 90 degrees of latitude and 180 of longitude are the most, and so are 59 minutes and 59 seconds.

In a locale without UTF-8, a question mark stands for each letter of a name that is not in ASCII, as in the original. So it does here for the few other signs that the original spells out, such as an ellipsis, which the tables of the time zones do not have.

## Environment

- **`TZDIR`**\
  The directory with the tables and the compiled zone files. The default is `/usr/share/zoneinfo`.

- **`COLUMNS`**\
  The width of the menus. The default is 80.

- **`SHELL`**\
  Whether the line for the login file is for a C shell.

## Files

- **`zone1970.tab`**\
  The zones with their countries, places, and comments. Without it, zone.tab has them.

- **`zonenow.tab`**\
  The zones for the choice `now`.

- **`iso3166.tab`**\
  The names of the countries.

## Exit status

Zero means a selection was confirmed. An error or end of input returns one.

## Related

[zdump(8)](zdump.md), [zic(8)](zic.md)

[Manual page](../../userland/man/pages/man1/tzselect.1) · [All commands](README.md)
