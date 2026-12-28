<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/adjtimex.8. Do not edit it by hand. -->

# adjtimex

Show, set, or estimate the rate of the system clock.

Compared with **adjtimex 1.29**, the version in Debian 13, in 5 of its [8 test cases](../../userland/adjtimex/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Files](#files) · [Exit status](#exit-status) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Show the values of the kernel's clock.

```sh
adjtimex --print
```

Compare the clock with that of the hardware four times, 30 seconds apart.

```sh
adjtimex --compare=4 --interval=30 --utc
```

Set the rate.

```sh
adjtimex --tick 10001 --frequency=-300000
```

Note how the clock differs from that of another host.

```sh
adjtimex --log --host=ntp.example.org
```

Estimate the rate from these notes.

```sh
adjtimex --review
```

## Usage

```
adjtimex [option]...
```

The kernel keeps the system clock running at a rate that can be changed. adjtimex shows that rate and the kernel's other values, and sets them. It also finds the right rate: it compares the system clock with the hardware clock, or both with a right clock over days. Without an option it does nothing. Only root can change the clock.

A long option can have one dash or two, and can be cut short while it stays the only one. A number is the digits that a word starts with, and a word that starts with none is 0. Operands are ignored.

## Options

### Values

- **`-p`**, **`--print`**\
  Show the kernel's values, after any change. An offset, and the part of a second in the time, are in microseconds, or in nanoseconds when the status has 8192. The last line is the state of the clock, where it is not 0: 5 means that nothing keeps the clock right.

- **`-t usec`**, **`--tick=usec`**\
  The microseconds that each tick adds to the clock. With 100 ticks a second the usual length is 10000, and one more makes the clock 100 parts per million faster, which is 8.64 seconds a day. The kernel takes a tenth more or less.

- **`-f number`**, **`--frequency=number`**\
  A finer change of the rate. 65536 is one part per million, and the largest is 32768000 either way.

- **`-s usec`**, **`--singleshot=usec`**\
  Move the clock by this much, gradually and once. Only `-p` can stand beside it.

- **`-o number`**, **`--offset=number`**\
  The offset for the kernel's phase-locked loop, which the status has to turn on.

- **`-S number`**, **`--status=number`**\
  The bits of the status, as adjtimex(2) lists them.

- **`-m usec`**, **`--maxerror=usec`**\
  The maximum error.

- **`-e usec`**, **`--esterror=usec`**\
  The estimated error.

- **`-T number`**, **`--timeconstant=number`**\
  The time constant of the loop, which makes it follow slowly or quickly.

- **`-R`**, **`--reset`**\
  After a change, also set the clock to the time that it has. The kernel then drops what is left of a gradual change, and counts the clock as not kept right.

### The hardware clock

- **`-c[count]`**, **`--compare[=count]`**\
  Compare the clocks this many times, 8 without a count. Each line has the time of the hardware clock, how many seconds the system clock is ahead, and from the second line on the error of its rate, the tick, and the frequency. From the third on it also has the tick and the frequency that would end the error. The hardware clock counts as right, after the correction for its drift that `/etc/adjtime` has.

- **`-a[count]`**, **`--adjust[=count]`**\
  Compare the clocks, and set the suggested tick and frequency after the fifth comparison and each third one after it. With `--review`, set those of the review. A change of the rate by more than 1 percent is an error.

- **`--force-adjust`**\
  Let `--adjust` change the rate by more than 1 percent, also with `--review`.

- **`-i seconds`**, **`--interval=seconds`**\
  The time from one comparison to the next, 2 to 3599. The default is 10.

- **`-u`**, **`--utc`**\
  The hardware clock has UTC. The default is local time without summer time. A clock that is off by whole hours is corrected, so this matters only for zones with a part of an hour, and a clock that is more than 13 hours off gets a warning.

- **`-n`**, **`--nointerrupt`**\
  Look at the clock until its second changes, and do not wait for its interrupt. adjtimex also does so when no interrupt comes.

- **`-d`**, **`--directisa`**\
  Use the ports of the clock and not its device. See [Limits](#limits).

### The log

- **`-l[file]`**, **`--log[=file]`**\
  Add a line with the times of both clocks to this file, `/var/log/clocks.log` without a name. adjtimex shows what it knows about the time since the last line, from the boots and changes in `/var/log/wtmp`, the last correction in `/etc/adjtime`, and the kernel's values. Then it asks whether the clocks ran undisturbed, because only then does the review use that time. With `--compare`, the first and the last comparison go to the log before that line, and with `--adjust` each one does. It asks its questions then too, so a run without a person needs the answers in its input. When another program has the file locked with flock(2) for more than 10 seconds, nothing is added, and that is an error.

- **`-h server`**, **`--host=server`**\
  Also log the time of this NTP server.

- **`-w`**, **`--watch`**\
  Also log a time that you type: press Enter when a clock that you trust shows a time, type that time in the zone that the question names, and then how wrong it could be, in seconds.

- **`-r[file]`**, **`--review[=file]`**\
  Estimate from the log how wrong the rates of both clocks are, with the correction that [hwclock(8)](hwclock.md) should make each day, and the tick and frequency for the system clock.

Beside these four options, those that set values are ignored, with a warning. `--print` is ignored without one.

### Other options

- **`-V`**, **`--verbose`**\
  Say more about each step.

- **`--help`**\
  Print a summary of the options.

- **`-v`**, **`--version`**\
  Print the version.

## Files

- **`/var/log/clocks.log`**\
  The log. A line has the date, the time and the error of the right clock or two zeros, the time of the system clock, the tick, the frequency, y or n for whether the clock ran undisturbed since the line before, and the time of the hardware clock with its own y or n. A line that is not of this kind is ignored.

- **`/etc/adjtime`**\
  The drift of the hardware clock, from [hwclock(8)](hwclock.md).

- **`/var/log/wtmp`**\
  The boots and the changes of the time.

- **`/dev/rtc`**, **`/dev/rtc0`**, **`/dev/misc/rtc`**\
  The hardware clock is the first of these that there is.

## Exit status

0 on success, and 1 on an error.

## Limits

`--directisa` is refused when a hardware clock is to be read, because adjtimex reads it only through its device.

Debian's adjtimex 1.29 differs in these ways:

- With `-s` and another value to set, it prints its help and ends with 0. This one ends with an error.
- When the kernel refuses a value, it sets one tick after another to find the range. This one prints the range without setting anything.
- It compares clocks only for a user who may set them. This one needs only to read them.
- At the end of its input it asks its questions for ever. This one ends with an error, and does not log the line that it asked about.
- It reads a time that you type as whole seconds of the system clock's day. This one counts a fraction, takes the closest day, and asks again when it cannot read the time.
- `--host` runs ntpdate(8) there. This one asks the server itself, and takes half of the round trip as the error, or half a millisecond if that is more.
- `--review` with `--adjust` changes the rate there by more than 1 percent without `--force-adjust`, and options that set values are ignored without a warning.
- It corrects a drift in `/etc/adjtime` that has no time of a correction since 1970. This one does not. Without two right times to compare, this one leaves out the estimate, and without `/var/log/wtmp` it says so and suggests n.
- `--review` finds the rates with the least sum of squares over all the intervals of the log, each weighed by its error, as its manual page says. Debian's loses digits when intervals are hours or days long, and then weighs the later ones more, so that its rates can differ from these by more than a tenth. With one interval, or where only one of the clocks ran undisturbed, both print the same.

The kernel decides which values it has. Breenix sets the tick, the frequency, and a gradual change, and refuses the rest. There `-p` shows 0 for the values that Breenix lacks, the time among them.

## Where it works

FreeBSD and macOS have no adjtimex(2), so the values cannot be read or set there.

## Related

[date(1)](date.md), [hwclock(8)](hwclock.md), [rdate(8)](rdate.md)

[Manual page](../../userland/man/pages/man8/adjtimex.8) · [All commands](README.md)
