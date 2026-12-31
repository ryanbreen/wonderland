<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/sa1.8. Do not edit it by hand. -->

# sa1

Collect the daily activity log.

Not compared with an original yet. It has [3 test cases](../../userland/sa1/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
sa1 [--boot | --rotate [iso] | --sleep [WORD ...]] [OPTION ...] [INTERVAL COUNT]
```

Add readings of the system's counters to the daily file, with the settings of [sysstat(5)](sysstat.5.md). A timer runs sa1 every few minutes.

Without operands sa1 adds one reading. With them it adds COUNT readings, INTERVAL seconds apart. The options are those of [sadc(8)](sadc.md), such as `-S`, `-C`, and `-D`, and come after those of the settings. With options alone sa1 marks a restart, as sadc does.

## Options

- **`--boot`**\
  Mark that the system started, and that its counters did so too.

- **`--sleep [WORD ...]`**\
  Write a comment that says that the system goes to sleep or comes back, with the WORDs.

- **`--rotate [iso]`**\
  Add a last reading to the file of yesterday. This is for a timer just after midnight. With the word iso the names of the files have the year and the month too, as with `-D`. With an option of sadc after it, put 1 1 at the end: as above, options alone mark a restart, here in the file of yesterday. The original does the same.

While another collector writes to the file, sa1 leaves its reading out, as with `-L` of sadc.

## Limits

A daily file of today that is not a data file, that has the form of another version of sysstat, or that is of another machine is an error, and stays. Move it away, or replace it with `-F`. One of another month is begun anew, when it says from which month it is.

A folder that does not exist is an error, where the original does nothing and reports success.

## Environment

- **`SA_DIR`**\
  The folder of the daily files, in place of the one of the settings. The original does not have this.

- **`S_TIME_DEF_TIME`**\
  UTC makes the days of the daily files those of UTC.

## Files

`/etc/sysstat/sysstat`\
`/var/log/sysstat/saDD`\
`/var/log/sysstat/saYYYYMMDD`

## Related

[sar(1)](sar.md), [sadf(1)](sadf.md), [sysstat(5)](sysstat.5.md), [sa2(8)](sa2.md), [sadc(8)](sadc.md)

[Manual page](../../userland/man/pages/man8/sa1.8) · [All commands](README.md)
