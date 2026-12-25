<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/sysstat.5. Do not edit it by hand. -->

# sysstat

Settings of the daily activity files.

> [!NOTE]
> **Limits:** If HISTORY or COMPRESSAFTER is not a whole number of days, sa2 still writes its report, but removes and compresses nothing, whatever the other setting is, and ends with an error. With the original, `-1` as HISTORY removes every file.

## Usage

```
/etc/sysstat/sysstat
```

[sa1(8)](sa1.md) and [sa2(8)](sa2.md) take their settings from this file. It is a shell script that assigns variables, and a shell reads it, so a value can have quotes, another variable, or the output of a command in it. Only a user who may give root commands should be able to write to it.

Each setting has a default, and so has a system without the file.

- **`SA_DIR`**\
  The folder of the daily files and of their reports. The default is `/var/log/sysstat`.

- **`SADC_OPTIONS`**\
  The options that sa1 gives to [sadc(8)](sadc.md), such as `"-S DISK"`. They choose what a new file has, and an existing file keeps what it was made with. A file that does not set them asks for none, and without a file they are `-S` DISK.

- **`HISTORY`**\
  For how many days to keep a file. sa2 removes what is older, and the default is 7. The names of the files have the day of the month alone, as in sa07 and sar07. With more than 28 days they have the year and the month too, as in sa20261207, so that a month does not replace the one before.

- **`COMPRESSAFTER`**\
  After how many days sa2 compresses a file. The default is 10.

- **`ZIP`**\
  The program that compresses, without options. The default is xz.

- **`UMASK`**\
  The permissions that new files do not have, as for umask in sh(1). The default is 0022.

- **`YESTERDAY`**\
  With no, sa2 reports the day that it runs on. Otherwise it reports the day before.

- **`REPORTS`**\
  With false, sa2 writes no report, and only compresses and removes old files.

- **`REPEAT_HEADER`**\
  After how many lines a report has its heading again. By default it has one, at its start.

- **`DELAY_RANGE`**\
  sa2 waits for a random time of at most this many seconds before it starts, so that many machines on one disk do not all write at once. The default is 0.

TZ, `S_TIME_DEF_TIME`, and `S_TIME_FORMAT`, which [sar(1)](sar.md) has, count for sa1 and sa2 if the file exports them.

A file is older than a number of days when it was last changed at least one more than that many times 24 hours ago, as with `-mtime` of [find(1)](find.md). With 7 a file goes when 8 whole days have passed.

## Environment

HISTORY, YESTERDAY, REPORTS, and `REPEAT_HEADER` count where the file does not set them.

## Related

[sar(1)](sar.md), [sa1(8)](sa1.md), [sa2(8)](sa2.md), [sadc(8)](sadc.md)

[Manual page](../../userland/man/pages/man5/sysstat.5) · [All commands](README.md)
