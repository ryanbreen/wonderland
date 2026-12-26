<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/rtcwake.8. Do not edit it by hand. -->

# rtcwake

Sleep until a real-time clock's alarm wakes the system.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [16 test cases](../../userland/rtcwake/suite).

> [!NOTE]
> **Limits:** The original also stops show and disable when the clock may not wake the system.
>
> Where daylight time is the negative one, as in Europe/Dublin and Africa/Casablanca, `-v` shows another name and offset of the zone than the original: IST and 0 in Dublin, where that has GMT and `-3600`.

## Examples

Set the alarm for an hour from now, without going to sleep.

```sh
rtcwake -m no -s 3600
```

## Usage

```
rtcwake [options] [-s seconds | -t time_t | --date timestamp]
```

Set the wake alarm of a real-time clock, `/dev/rtc0` unless `-d` names another, and put the system to sleep until it fires. The alarm is set with rtc(4)'s `RTC_WKALM_SET` request, after the clock's own time is read with `RTC_RD_TIME`, and sleeping writes the mode to `/sys/power/state`.

Before it opens the device, in every mode and in a dry run, rtcwake checks that the device's number, through any link, is one that a clock under `/sys/class/rtc` lists in its dev file, and otherwise stops with "not a real-time clock": opening some other devices has effects of its own, and opening a watchdog starts its timer. rtcwake holds the device without opening it (open(2)'s `O_PATH`) while it checks, then opens only the device it held, so a link changed in between is not followed. Where `O_PATH` is missing, no device is taken for a clock.

Before it sets an alarm for a sleep state or off, rtcwake checks `/sys/class/rtc/NAME/device/power/wakeup`, and stops when the clock may not wake the system or the file is missing. The modes no, on, show, and disable do not need it. When the system is awake again, the spent alarm is turned off.

Times are shown in UTC for a clock that keeps UTC, and in local time for one that keeps that. The time of `--date` is local time either way.

Whether the clock keeps UTC or local time comes from the third line of the adjust file, `/etc/adjtime`, unless `-u` or `-l` says. Without the file, rtcwake assumes UTC and says so.

## Options

- **`-s`**, **`--seconds seconds`**\
  Wake that many seconds from now.

- **`-t`**, **`--time time_t`**\
  Wake at that many seconds after the epoch, which must be in the future.

- **`--date timestamp`**\
  Wake at a date and time: YYYYMMDDhhmmss, YYYY-MM-DD hh:mm\[:ss], hh:mm\[:ss] today, today, tomorrow, `@seconds`, or an offset such as +5min.

- **`-m`**, **`--mode mode`**\
  The mode, from [Modes](#modes).

- **`-d`**, **`--device name`**\
  The clock, such as rtc1, under `/dev`.

- **`-n`**, **`--dry-run`**\
  Do everything but set the alarm and sleep.

- **`-a`**, **`--auto`**\
  Read the clock's time scale from the adjust file (the default).

- **`-A`**, **`--adjfile file`**\
  Read *file* in place of `/etc/adjtime`.

- **`-u`**, **`--utc`**\
  The clock keeps UTC.

- **`-l`**, **`--local`**\
  The clock keeps local time.

- **`--list-modes`**\
  List the modes this system offers and exit.

- **`-v`**, **`--verbose`**\
  Say what rtcwake reads and does.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Modes

- **`standby`**, **`freeze`**, **`mem`**, **`disk`**\
  A sleep state from `/sys/power/state`. The default is suspend, which is written as it is.

- **`off`**\
  Set the alarm and run shutdown `-h` `-P` now.

- **`no`**\
  Set the alarm and do nothing more.

- **`on`**\
  Set the alarm and wait on the clock until it fires, without sleeping.

- **`disable`**\
  Turn off an alarm that is set.

- **`show`**\
  Show the alarm that is set.

## Exit status

0 on success, 1 on an error, and 127 when off finds no shutdown command.

## Related

rtc(4), [hwclock(8)](hwclock.md), [shutdown(8)](shutdown.md)

[Manual page](../../userland/man/pages/man8/rtcwake.8) · [All commands](README.md)
