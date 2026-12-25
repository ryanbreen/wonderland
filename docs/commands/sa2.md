<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/sa2.8. Do not edit it by hand. -->

# sa2

Write a daily activity report, and tidy up old files.

Compared with **sysstat 12.7.5**, the version in Debian 13, in all of its [1 test case](../../userland/sa2/suite).

> [!NOTE]
> **Limits:** The file is chosen by the day, so `-f`, `-o`, an interval, and a count are errors.

## Usage

```
sa2 [-DAYS] [OPTION ...]
```

Write the report of yesterday's activity beside the daily file, and then compress and remove old files, with the settings of [sysstat(5)](sysstat.5.md). A timer runs sa2 once a day, just after midnight.

The options choose the reports, as in [sar(1)](sar.md): `-A` for all of them, and `-u` for the use of the processors, which is also what sa2 reports without an option. With `-1` the report is of yesterday, with `-2` of the day before, and so on. `YESTERDAY=no` in the settings makes it the current day.

The daily file saDD gives the report sarDD, and saYYYYMMDD gives sarYYYYMMDD. If the file of that day does not exist, sa2 does nothing.

Dates in the report are as in ISO 8601.

Files older than COMPRESSAFTER are given to the program ZIP, and files older than HISTORY are removed. This is for daily files, reports, and either of them after compression, in the folder and in the folders in it. No other file is touched, and no symbolic link.

A new report takes the place of an old one once it is complete. A report of a damaged file has what comes before the damage, does not replace an older report, and is an error.

## Environment

- **`SA_DIR`**\
  The folder of the daily files, in place of the one of the settings. The original does not have this.

- **`S_TIME_DEF_TIME`**\
  UTC makes the days of the daily files those of UTC.

## Files

`/etc/sysstat/sysstat`\
`/var/log/sysstat/sarDD`\
`/var/log/sysstat/sarYYYYMMDD`

## Exit status

0 if all went well, and otherwise not 0. The original reports success always, also when the program that compresses is missing.

## Related

[sar(1)](sar.md), [sadf(1)](sadf.md), [sysstat(5)](sysstat.5.md), [sa1(8)](sa1.md), [sadc(8)](sadc.md)

[Manual page](../../userland/man/pages/man8/sa2.8) · [All commands](README.md)
