<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/zic.8. Do not edit it by hand. -->

# zic

Compile civil time rules into zone files.

Compared with **GNU C Library 2.41**, the version in Debian 13, in all of its [8 test cases](../../userland/zic/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
zic [-Dv] [-b slim|fat] [-d directory] [-l zone] [-L leaps] [-m mode] [-p zone]
    [-r range] [-R @seconds] [-t file] [-u owner[:group]] [file...]
```

Read Zone, Rule, and Link records from each file. A dash names standard input. Install a TZif file for each zone and a hard link for each alias.

A Zone record gives a name, an offset east of universal time, a rule set or fixed seasonal adjustment, an abbreviation format, and an optional end date. Continue a zone with an end date on the next record, omitting the keyword and name. A Rule record gives a set name, start and end years, a dash, a month, a day selector, a clock reading, an adjustment, and substitution text. A Link record gives a target followed by its alias.

## Options

- **`-d directory`**\
  Choose the output tree. The default is `/usr/share/zoneinfo`.

- **`-D`**\
  Require existing parent directories.

- **`-b slim|fat`**\
  Use a minimal compatibility block (slim, the default), or include transitions representable with signed 32-bit seconds (fat). When the final rules fit a TZ string, the footer describes future changes or gives the final fixed abbreviation and offset. Recurring rules omit the daylight offset when clocks advance one hour and omit each transition time that falls at 02:00 local wall time.

- **`-l zone`**\
  Create localtime in the output tree. A dash removes the link.

- **`-t file`**\
  Set the localtime destination explicitly.

- **`-p zone`**\
  Create the historical posixrules alias. A dash removes it.

- **`-L file`**\
  Read Leap records from this file. Explicit transition times include the accumulated correction. A stationary leap uses universal time, and a rolling leap uses local wall time. Fat output keeps explicit changes through at least the year following the last leap, unless restricted by `-r`.

- **`-m mode`**\
  Set the output file permissions in octal.

- **`-u owner[:group]`**\
  Set ownership by name or number. An empty field preserves that ID.

- **`-r [@start][/@end]`**\
  Retain data from start through the second before end, in seconds from the epoch. With `-L`, these seconds count leap seconds. Use the placeholder abbreviation `-00` outside the range.

- **`-R @seconds`**\
  Keep explicit changes through the given epoch time even for recurring rules.

- **`-v`**\
  Warn about chained aliases and unusual abbreviation lengths.

- **`--help`**, **`--version`**\
  Show usage or version information and exit.

## Limits

A slim file of the usual zone data has the same bytes as the reference's. A fat file has the same changes, but leaves out the indicators for standard and universal time, and its 32-bit block has no entry for the changes that come before 1901. With both `-L` and `-r`, the file keeps every leap second, outside the range too. When the last rules leave a zone in daylight time for good, the footer names only the daylight type. A footer with an abbreviation of fewer than three characters, or with characters other than letters, digits, +, and `-`, isn't portable. Wonderland's commands read it, but other programs can fall back to the last explicit change, or to universal time.

Input years range from `-10000` through 10000. Recurring rules without a representable POSIX footer are expanded through at least 2501. Use a trusted directory for installation.

## Related

[zdump(8)](zdump.md), [tzselect(8)](tzselect.md)

[Manual page](../../userland/man/pages/man8/zic.8) · [All commands](README.md)
