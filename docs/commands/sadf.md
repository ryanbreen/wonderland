<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/sadf.1. Do not edit it by hand. -->

# sadf

Export recorded system activity.

Compared with **sysstat 12.7.5**, the version in Debian 13, in all of its [8 test cases](../../userland/sadf/suite).

> [!NOTE]
> **What's missing:** SVG pictures (`-g`), raw counters (`-r`), and converting the files of older versions (`-c`). [Limits](#limits) has more.

## Usage

```
sadf [-d | -j | -J | -p | -x] [OPTION ...] [INTERVAL [COUNT]] [FILE | -DAYS]
     [-- REPORT ...]
```

Print the samples of an activity file for another program. FILE is a file that sar or sadc wrote, or a folder with daily files. The files of sysstat are readable too, as [sar(1)](sar.md) says. Without it, read today's daily file, or that of the given number of DAYS ago.

After two dashes come the reports and the options of [sar(1)](sar.md) that choose processors, devices, file systems, interfaces, or interrupts. Without them the report is `-u`. For example, `sadf -j -- -r` exports the use of memory.

INTERVAL takes the samples that are at least that many seconds apart, and COUNT is how many of them to print.

## Options

- **`-C`**\
  Include the comments of the file.

- **`-H`**\
  Print what the file says about itself: the program that wrote it, the system, the time, and which reports it has. With `-j` or `-x`, print only what the document says about the file, and no samples. `-d` and `-p` have nothing to say about it, and print the same with `-H` as without.

- **`-T`**\
  Give times as the local time here, not as UTC.

- **`-t`**\
  Give times as they were where the file was recorded.

- **`-U`**\
  Give times as seconds since 1970. JSON and XML still have dates.

- **`-P LIST`**\
  Report these processors, as in sar.

- **`--dev=LIST`**, **`--fs=LIST`**, **`--iface=LIST`**, **`--int=LIST`**\
  Report only these disks, file systems, interfaces, or interrupts.

- **`-s [TIME]`**, **`-e [TIME]`**\
  Start or end at a time, as in sar. A time of day is in UTC, or with `-T` or `-t` in the time zone that these give.

- **`-V`**, **`--help`**\
  Print the version, or a summary of the options.

## Formats

- **`-p`**\
  A line for each value: the host, the interval, the time, the item or a dash, the name of the value, and the value, with a tab between them. This is the format without an option.

- **`-d`**\
  A heading that begins with #, then a line for each item, with a semicolon between the fields. The reports follow one another. With `-h` each sample is one line that has every report.

- **`-j`**\
  One JSON document with the host and each sample's reports.

- **`-x`**\
  The same as an XML document.

- **`-J`**\
  A JSON object on each line for each report of each sample, and for each restart and, with `-C`, each comment, whose type is event. This format is an addition.

## Environment

- **`S_TIME_DEF_TIME`**\
  UTC makes the days of the daily files those of UTC.

- **`SA_DIR`**\
  The folder of the daily files, in place of `/var/log/sysstat`.

## Limits

These options of the original are refused with an error: `-c`, which converts the files of older versions, `-g` and its `-O`, which draw SVG pictures, `-l`, which exports to a PCP archive, and `-r`, which prints raw counters. `-H` with `-J` is an error too.

`-d` puts the names of the USB report's columns in the order of its values. The original has the maker and the product first in the heading and last in the values.

In JSON and XML the characters of comments and names that have a meaning there are escaped, where the original writes them as they are and the document may not be valid. Bytes that are not UTF-8 become the replacement character. `-d` and `-p` have a ? in place of each control character.

Where a file is damaged or ends within a sample, sadf prints what comes before that, ends the document, and then reports an error.

## Related

[sar(1)](sar.md), [sysstat(5)](sysstat.5.md), [sa1(8)](sa1.md), [sa2(8)](sa2.md), [sadc(8)](sadc.md)

[Manual page](../../userland/man/pages/man1/sadf.1) · [All commands](README.md)
