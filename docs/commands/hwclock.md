<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/hwclock.8. Do not edit it by hand. -->

# hwclock

Read and set the hardware clock.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 15 of its [18 test cases](../../userland/hwclock/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Functions](#functions) · [Dates](#dates) · [Files](#files) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Examples

Print the time of the hardware clock, which runs in UTC.

```sh
hwclock --show --utc
```

Set it from the system clock, and learn how fast it drifts.

```sh
hwclock --systohc --update-drift
```

Tell what it will show in a month.

```sh
hwclock --predict --date='+1 month'
```

## Usage

```
hwclock [function] [option...]
```

The hardware clock runs while the machine is off. The system clock runs in the kernel, which starts it from the hardware clock at boot. hwclock reads the hardware clock, sets one clock from the other, and corrects a hardware clock that runs fast or slow. Without a function, it prints the time.

Setting a clock takes the rights of root.

## Options

- **`-u`**, **`--utc`**\
  The hardware clock has UTC.

- **`-l`**, **`--localtime`**\
  It has local time. Without either, `/etc/adjtime` says which it is, or it is UTC.

- **`-f`**, **`--rtc=device`**\
  Use this clock. The default is the first of `/dev/rtc0`, `/dev/rtc`, and `/dev/misc/rtc`.

- **`--date=time`**\
  The time for `--set` and `--predict`, as under [Dates](#dates).

- **`--delay=seconds`**\
  Set the clock this long after a second of the system clock starts. The default is 0.5 for the clock of a PC, whose next second starts half a second after it is set, and for a clock whose kind sysfs does not tell. For others it is 0.

- **`--update-drift`**\
  With `--set` or `--systohc`, compare the clock with the new time, and correct the drift in `/etc/adjtime`. That takes at least four hours since the last calibration. A drift of more than 2145 seconds a day is not believed, and becomes 0.

- **`--adjfile=file`**\
  Use this file, and not `/etc/adjtime`.

- **`--noadjfile`**\
  Use no such file. This needs `-u` or `-l`.

- **`--param-index=number`**\
  The index of a parameter that has more than one value. The default is 0.

- **`--directisa`**\
  On an x86 PC, use the ports of the clock and not its device. Other machines have no such ports, and the option does nothing there. See [Limits](#limits).

- **`--test`**\
  Change nothing, neither a clock nor a file, and print what would be done.

- **`-v`**, **`--verbose`**\
  Print each step.

- **`-D`**, **`--debug`**\
  An old name of `--verbose`. It prints that it is one, and does nothing else.

- **`-h`**, **`--help`**\
  Print a summary of the options.

- **`-V`**, **`--version`**\
  Print the version.

## Functions

Give at most one.

- **`-r`**, **`--show`**\
  Print the hardware clock's time, in local time and with a fraction. hwclock waits for a second of the clock to start, and prints the time that it had when hwclock started.

- **`--get`**\
  Print the time with the drift corrected.

- **`-s`**, **`--hctosys`**\
  Set the system clock from the hardware clock, with the drift corrected, and tell the kernel the time zone, as `--systz` does.

- **`-w`**, **`--systohc`**\
  Set the hardware clock from the system clock. When the system clock is stepped while hwclock waits for a second to start, hwclock follows it.

- **`--set`**\
  Set the hardware clock to the time of `--date`.

- **`-a`**, **`--adjust`**\
  Add the time that the clock has lost since it was last set or adjusted. A difference of less than a second is left for later.

- **`--systz`**\
  Tell the kernel the time zone. When the hardware clock has local time, the first such call after a boot also moves the system clock by the zone, because the kernel took the clock's time for UTC.

- **`--predict`**\
  Print what the hardware clock will show at the time of `--date`, from its drift.

- **`--param-get=param`**\
  Print a parameter of the hardware clock: features, correction, bsm, or a number, which may be hexadecimal after 0x.

- **`--param-set=param=value`**\
  Set a parameter.

- **`--vl-read`**\
  Print the warnings of the clock about a low voltage, and nothing when there are none.

- **`--vl-clear`**\
  Clear those warnings. With `--vl-read`, they are printed first.

## Dates

A date is YYYY-MM-DD, or YY-MM-DD for 1969 to 2068, and a time is hh:mm or hh:mm:ss. Either can be alone: a date starts at midnight, and a time is today's. Between them is a blank or, before a time with seconds, a T. YYYYMMDDhhmmss is a form too. A day of the week in front, such as Wed, has to be the right one. A fraction of a second is dropped.

Other times are now, today, yesterday, tomorrow, @ and the seconds since 1970, and a length of time as +length, `-length`, or length ago. A length is one or more numbers with a unit: us, ms, s, min or m, h, d, w, month, or y, or a longer name of these.

## Files

- **`/etc/adjtime`**\
  The drift in seconds a day, the time of the last correction, and a 0, on the first line. The time of the last calibration is on the second line, and UTC or LOCAL on the third. A line that hwclock cannot read is reported, and counts as 0 or UTC. When the first line lacks a number at its end, the time in it may be cut short, and counts as 0 too. Without the time of the last correction, no drift is corrected.

## Exit status

0 on success, and 1 on an error.

## Limits

`--directisa` is refused on x86-64, where hwclock has no access to the ports. `--ul-debug`, an option of util-linux for its own developers, is refused.

util-linux clears the warnings with `--vl-clear` `--test`. This hwclock does not. It takes a delay that is not a number or has no end for a wrong one, where util-linux waits forever. Dates before 1970 are what they say. When `/etc/adjtime` has a drift but no time of the last correction, or its first line is cut short, util-linux corrects the drift since 1970, or since the time that is left of the line, which can set the system clock hours wrong. This hwclock corrects nothing then.

The kernel decides which clocks can tell when a second starts, have parameters, and warn of a low voltage. With a clock that cannot tell, hwclock finds the start of a second by reading it again and again. On Breenix `--param-get` tells the features of the clock, no clock warns of a low voltage, and `--systz` and `--hctosys` set the time zone of the kernel as on Linux.

## Related

[date(1)](date.md), [adjtimex(8)](adjtimex.md), [rtcwake(8)](rtcwake.md)

[Manual page](../../userland/man/pages/man8/hwclock.8) · [All commands](README.md)
