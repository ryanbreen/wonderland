<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/shutdown.8. Do not edit it by hand. -->

# shutdown

Announce and schedule a system transition.

Compared with **sysvinit 3.14**, the version in Debian 13, in all of its [11 test cases](../../userland/shutdown/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Systems](#systems) · [Limits](#limits) · [Files](#files) · [Related](#related)

## Examples

Restart in a quarter of an hour, and tell the users why:

```sh
shutdown -r +15 "New kernel. Save your work."
```

Think better of it:

```sh
shutdown -c "The restart is on Sunday instead."
```

Turn the machine off now:

```sh
shutdown -hP now
```

## Usage

```
shutdown [-akfFqQ] [-t SECONDS] [-r | -h [-H | -P]] TIME [MESSAGE...]
shutdown -c [MESSAGE...]
```

Tell the logged-in users that the system is going down, and then ask init to take it down. Without `-r` or `-h`, the system goes to maintenance: one shell for root, and no services.

TIME is now, a local hh:mm, or a number of minutes. A plus sign may stand before the minutes, and +hours:mm is a delay too. When there is time left, the command says when the system goes down, and returns. The countdown goes on in a process of its own, also when the terminal is gone, until `shutdown -c` or a termination signal cancels it. There is one shutdown at a time. On Linux, that counts a countdown of the original too.

The users see the notice with MESSAGE at once when less than 15 minutes are left, and then every hour, every 30 minutes in the last 3 hours, every 15 in the last hour, and every minute in the last 10. During the last five minutes the command keeps users from logging in: it creates `/run/nologin`, with MESSAGE, unless that file exists. This is so with `-k` too, up to the end. Cancellation removes only the files that the command created.

A countdown can fail in the end, such as when init does not answer. The system stays up then, the users get a notice with the reason, and it goes to the system log. Nothing of the shutdown is left, so the next one can start.

Only root may schedule a transition or cancel one. Other callers may send an immediate warning with `-k`. Every refusal exits 1.

## Options

Options may stand after TIME as well, up to a `--`. When `-r` and `-h` are both given, the last one counts, and so it is with `-H` and `-P`.

- **`-r`**\
  Restart.

- **`-h`**\
  Halt, or turn the power off, as init is set up.

- **`-H`**\
  With `-h`: halt, and leave the power on.

- **`-P`**\
  With `-h`: turn the power off.

- **`-k`**\
  Only send the warnings, and leave the system running. With a delay, users cannot log in during its last five minutes.

- **`-c`**\
  Cancel the shutdown that is waiting. MESSAGE goes to the users.

- **`-a`**\
  Go ahead only while root or a user who is named in `/etc/shutdown.allow` is logged in on a virtual console, tty1 and so on. Without that file, go ahead. This is for the keys Ctrl, Alt, and Delete, whose line in `/etc/inittab` runs shutdown.

- **`-t SECONDS`**\
  Give processes this long to end, between the signal that asks them to and the one that ends them. Init waits for 3 seconds otherwise. Only on Linux.

- **`-f`**\
  Skip the file system checks of the next start. This creates /fastboot, which the scripts of that start look for. Only on Linux.

- **`-F`**\
  Check the file systems at the next start. This creates /forcefsck. Only on Linux.

- **`-q`**\
  Send notices only every hour, 10 and 5 minutes before the end, and at the end. The first one goes out at once when less than 15 minutes are left, as with `-Q`.

- **`-Q`**\
  Send only the first notice, if less than 15 minutes are left, and the last one.

## Systems

On Linux, shutdown writes its request to the FIFO `/run/initctl`, which the init of sysvinit reads. On Debian, systemd reads it too. systemd turns the power off for every kind of halt, `-H` included, and it uses its own times instead of those of `-t`. Where nothing reads that FIFO, as in most containers, the request is refused before any user is told of it.

On Breenix, init is asked through `/run/breenix/svc.sock`, and it writes the shutdown record when the system stops. The options `-f`, `-F`, and `-t` are refused there: nothing in a start of Breenix looks for the two files, and each service has a time of its own.

The init of macOS and of FreeBSD takes no such requests, so there a request is refused before any user is told of it. Use the shutdown of that system. Only `-k` and `-c` work there.

## Limits

The original stays in the foreground until the end. This command returns at once, as the one of systemd does, which Debian has unless sysvinit is installed. The option `-c` does not cancel a countdown that the original began. Use the original for that. The option `-n`, a shutdown without init, is refused. SECONDS must be a whole number: the original takes any text, and reads what it can. With `-a`, the reason for a refusal goes to standard error, and not to the console.

A plain file at `/run/initctl` is refused with "not a FIFO" and status 1. The original writes its request to that file, where no init reads it. A `/run/nologin` that is there already stays as it is. The original replaces it, and removes it at the end.

The original refuses to start while any process has the ID in `/run/shutdown.pid`. This command does so only when that process is a shutdown that is older than the file. It does not notice a countdown of the original after the clock was set forward.

## Files

- **`/etc/shutdown.allow`**\
  One user name on each line. Empty lines and lines that start with # do not count.

- **`/run/shutdown`**\
  Holds the lock of a countdown and the socket that cancels it. On Breenix the directory is `/run/breenix/shutdown`, and on macOS and FreeBSD `/var/run/shutdown`.

- **`/run/shutdown.pid`**\
  The process ID of a countdown, on Linux. The file of a countdown that was killed is left over, and the next shutdown replaces it, whoever has that ID by then.

- **`/run/nologin`**\
  Keeps users from logging in. On macOS and FreeBSD this is `/var/run/nologin`.

## Related

[wall(1)](wall.md), [halt(8)](halt.md), and [telinit(8)](telinit.md)

[Manual page](../../userland/man/pages/man8/shutdown.8) · [All commands](README.md)
