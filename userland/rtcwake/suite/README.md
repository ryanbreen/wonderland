# rtcwake cases

The daily options are `-m -s -t -d -n -u -l`. Full coverage adds `-a -A --date
--list-modes -v -h -V`. See
[rtcwake(8)](https://man7.org/linux/man-pages/man8/rtcwake.8.html) and
[rtc(4)](https://man7.org/linux/man-pages/man4/rtc.4.html).

The reference is util-linux 2.41.5's rtcwake in the pinned Debian image
(`tools/bcapture/linux.Dockerfile`). The capture container has no real-time
clock, and no test may suspend or power off a machine, so every case either
stops at an option check or names a clock that does not exist. The suite pins
the checks and their order: a missing wake time (and `-s 0`), bad seconds,
times, dates, and modes, the mutually exclusive groups, a bad option or
missing value, and the missing clock under each way of giving the time (`-s`,
`-t`, `--date`, and none for `show` and `disable`), with `-v` and `-n`.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed.

## Observed behavior and host tests

How rtcwake behaves with a clock was observed by running the reference in
the pinned image against a stand-in clock and sysfs tree, read as a black
box: the order of the checks (options, the adjust file, the wake time, the
clock, its wakeup file, its time), the verbose block, the arithmetic (an
alarm `-s` seconds from the clock's time plus one, less the system clock's
lead), the `wakeup from "MODE" using DEVICE at CTIME` line, the backward-time
refusal, and turning the spent alarm off after waking. The host tests
(`cargo test -p rtcwake`) drive the same code over a fake clock, sysfs, and
shutdown command, and never sleep or power off: they cover `no`, `on`, `off`,
`show`, `disable`, and the sleep modes, `-n`, `-v`, `-t`, every documented
`--date` form, `--list-modes`, a clock that may not wake the system, a missing
adjust file (which means UTC), a local clock, clock errors, and the argument
checks.

The default mode, `suspend`, is written to `/sys/power/state` as given, as
the reference writes it. On Breenix, rtcwake needs the clock's wake alarm
(RTC_WKALM_SET and RTC_WKALM_RD), its wakeup file in sysfs, and
`/sys/power/state`. Where a kernel lacks one, rtcwake reports the error the
call returned, as rtcwake(8) documents.
