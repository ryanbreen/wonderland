<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/shutdown.8. Do not edit it by hand. -->

# shutdown

Announce and schedule a system transition.

Compared with **sysvinit 3.14**, the version in Debian 13, in all of its [10 test cases](../../userland/shutdown/suite).

**Where it works:** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **Limits:** The options `-a`, `-f`, `-F`, `-n`, and `-t` are refused: there is no list of the users who may shut down, no request to skip or force the next file system check, no shutdown without init, and no way to choose the seconds between the two signals that end processes.

## Usage

```
shutdown [-kqQ] [-r | -h [-H | -P]] TIME [MESSAGE...]
shutdown -c [MESSAGE...]
```

Tell the logged-in users that the system is going down, and then ask init to take it down. The default is maintenance. Use `-r` to restart, `-h` to halt, and `-hP` to turn off power. The explicit halt modifier is `-H`. TIME is now, a local hh:mm, or a number of minutes. A plus sign may stand before the minutes, and +hours:mm is a delay too. The command stays in the foreground until the deadline.

Options may stand after TIME as well, up to a `--`. When `-r` and `-h` are both given, the last one counts, and so it is with `-H` and `-P`.

Use `-k` to send warnings through wall without changing levels. Use `-q` to reduce warnings and `-Q` to send only the final warning. Use shutdown `-c` \[MESSAGE...] to cancel a pending countdown. An interrupt or termination signal cancels it as well. During the last five minutes a real countdown creates `/run/nologin` unless it already exists. Cancellation removes only the file it created. PID 1 writes the shutdown record when the system stops.

Only root may schedule a transition or cancel one. Other callers may send an immediate warning with `-k`. A refused request, and `-H` or `-P` without `-h`, print the reason and the usage on standard error and exit 1.

## Systems

Only the init of Breenix is asked, through `/run/breenix/svc.sock`. On Linux, macOS, and FreeBSD another init runs the system, and shutdown cannot ask it: a request is refused before any user is told of it, and exits 1. Use the shutdown of that system there. The warnings of `-k` and the countdown that `-c` cancels work on every system.

## Files

- **`/run/breenix/shutdown`**\
  Holds the lock of a countdown and the socket that cancels it. On Linux the directory is `/run/shutdown`, and on macOS and FreeBSD `/var/run/shutdown`.

- **`/run/nologin`**\
  Keeps users from logging in.

## Related

[wall(1)](wall.md), [halt(8)](halt.md), and [telinit(8)](telinit.md)

[Manual page](../../userland/man/pages/man8/shutdown.8) · [All commands](README.md)
