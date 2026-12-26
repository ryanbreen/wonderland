<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/watchdog.8. Do not edit it by hand. -->

# watchdog

Restart the machine when it is no longer healthy.

Compared with **watchdog 5.16**, the version in Debian 13, in 13 of its [14 test cases](../../userland/watchdog/suite).

**Where it works:** Linux: yes · macOS: only without a restart (`-q`) · FreeBSD: only without a restart (`-q`) · Breenix: yes

> [!NOTE]
> See [Limits](#limits) and [Differences](#differences) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Checks](#checks) · [Failures](#failures) · [Tests](#tests) · [The restart](#the-restart) · [Exit status](#exit-status) · [Files](#files) · [Limits](#limits) · [Differences](#differences) · [Related](#related)

## Examples

See what the settings would do, for five rounds, and change nothing:

```sh
watchdog -F -q -v -X 5
```

Try new settings from a file here:

```sh
watchdog -F -q -v -c ./watchdog.conf
```

Run it as a service that stays in the foreground:

```sh
watchdog -F
```

Stop it, and the timer of the device with it:

```sh
kill $(cat /var/run/watchdog.pid)
```

## Usage

```
watchdog [-Fbfqsv] [-c FILE] [-X COUNT]
```

Run the checks of `/etc/watchdog.conf` once in each interval. If one of them fails, and stays that way, run the program that repairs it, or else end the system in good order and restart it.

Between the checks, feed the watchdog device, a timer that resets the machine when nothing feeds it any more. So a machine that hangs, or that can no longer run watchdog, restarts too.

A new configuration file checks nothing and opens no device. [watchdog.conf(5)](watchdog.conf.5.md) has the settings, and `-F` `-q` `-v` shows what they do without a risk.

watchdog puts itself in the background, and logs to syslog as a daemon. Its PID is in `/var/run/watchdog.pid`. SIGTERM, SIGINT, or SIGHUP stops it, its tests, and the timer of the device, unless the kernel was built to let nobody stop that. A watchdog that is killed in another way leaves the timer running, and the machine is reset when it ends.

## Options

- **`-c`**, **`--config-file FILE`**\
  Read the settings from FILE, not from `/etc/watchdog.conf`.

- **`-F`**, **`--foreground`**\
  Stay in the foreground, and print the log on standard error too. A service manager wants this.

- **`-q`**, **`--no-action`**\
  Never restart the machine, and leave the device alone. The checks, the tests, and the repairs run as always.

- **`-v`**, **`--verbose`**\
  Log what each check finds, and not only what fails.

- **`-s`**, **`--sync`**\
  Write the changes in memory to the disks in each round.

- **`-b`**, **`--softboot`**\
  Act on the first failure. This is retry-timeout = 0.

- **`-f`**, **`--force`**\
  Take an interval that is not shorter than the timeout of the device, or a max-load-1 of 1. Without `-f`, both are refused. This also leaves the PID file alone, so that a second watchdog can run.

- **`-X`**, **`--loop-exit COUNT`**\
  Stop after COUNT rounds.

- **`--help`**\
  Show the usage.

- **`--version`**\
  Show the version.

## Checks

Each round has them in this order. All but the first need a setting:

- Can one more file be opened?
- Is the load average low enough?
- Is there enough memory, and is not too much of the swap in use?
- Is a sensor too hot?
- Is a file there, and did it change lately?
- Is the process of a PID file still there?
- Did a network interface receive anything since the last round?
- Does an address answer a ping?
- Do your own tests pass?

## Failures

A failed check gets retry-timeout to pass again. After that, repair-binary runs with the number of the error and the name of what failed. If it exits 0, the check gets another chance, up to repair-maximum times. Any other status restarts the machine, and so does a failure that nothing repairs.

Too little memory and a sensor that is too hot count at once. There is no retry and no repair for them.

The error is a number of errno(3), or one of these. A test may exit with them too:

- **`255`**\
  Restart the machine.

- **`254`**\
  Reset the machine at once. End no process, and unmount nothing. On Breenix, a machine without a watchdog device needs init for this, which first kills every process.

- **`253`**\
  The load average is too high.

- **`252`**\
  It is too hot. The machine is powered off, not restarted.

- **`251`**\
  `/proc/loadavg` does not hold the three averages.

- **`250`**\
  The file did not change in time.

- **`248`**\
  A signal ended the program.

- **`247`**\
  The program, or the file system, took too long.

- **`245`**\
  The test does not know yet. It counts as neither passed nor failed.

## Tests

A test-binary runs without an argument, and exits 0 if all is well. watchdog does not wait for it: the result counts in the round after the one in which it ends, and only then does it run again. A test that runs longer than test-timeout is killed and has failed.

Each test has a process group of its own. What a test leaves there in the background goes on when the test has ended, and stops with watchdog.

A test or a repair that has to stop because watchdog does, and a repair that takes too long, gets SIGTERM, and SIGKILL a second later.

Each program in `/etc/watchdog.d` is a test with its own repair. watchdog runs it with the argument test. If that fails, it runs the same program with three: repair, the status, and the name of the program. It looks for them once, when it starts, and leaves out hidden files.

What the programs print goes to test-bin.stdout, test-bin.stderr, repair-bin.stdout, and repair-bin.stderr in `/var/log/watchdog`. With `-F`, it goes to the terminal.

## The restart

The end of the system has these steps, and watchdog feeds the device until the last one:

- Send mail to the administrator with `/usr/lib/sendmail`, and give it ten seconds.
- Tell init to start nothing more. Send SIGTERM to each process, wait for sigterm-delay at most, and send SIGKILL to the rest.
- Add the shutdown to `/var/log/wtmp`, and turn off process accounting and the swap.
- Unmount the file systems, the newest first, and make the root file system read-only.
- Give the device one second, so that the hardware resets the machine. Without a device, the kernel restarts it.

On Breenix, init does all but the mail, as it does for [reboot(8)](reboot.md).

## Exit status

- **`0`**\
  A signal or `-X` stopped it, or it went to the background.

- **`1`**\
  An option or a setting is wrong, another watchdog runs, or the machine could not be restarted.

- **`2`**\
  The configuration file cannot be read, the interval is not above 0, or the log directory cannot be made.

## Files

- **`/etc/watchdog.conf`**\
  The settings.

- **`/etc/watchdog.d`**\
  Tests that bring their own repair.

- **`/var/log/watchdog`**\
  What the tests and the repairs print, and killall5.log, the processes that a restart ended.

- **`/var/run/watchdog.pid`**\
  The PID of the watchdog that runs.

- **`/var/run/watchdog.lock`**\
  Held by that watchdog, so that two cannot start at once. It stays there, and is empty.

## Limits

The restart and the device work on Linux and Breenix. On macOS and FreeBSD, watchdog runs only with `-q`, and the checks of the load, the memory, and an interface need Linux or Breenix.

No random seed is saved before the restart.

A test can run past test-timeout while something holds up the round, such as a sync that takes long. It has failed then all the same, and is killed as soon as the round goes on.

Some of what a test started can go on after watchdog has stopped, as all of it does with Debian's: a program that left the process group of the test, such as one that was started with setsid, and a group in which every process was replaced between two rounds, because watchdog then no longer knows that the group is its own.

## Differences

These differ from Debian's watchdog, so that a mistake costs less:

- Only a character device is taken as the watchdog device, and only a regular file as heartbeat-file. Debian's takes a regular file as the device, and writes over its start.
- If the kernel would refuse the restart, as it does in most containers, nothing is ended or unmounted. watchdog says so, and exits 1.
- SIGINT and SIGHUP stop it as SIGTERM does. They end Debian's with the timer of the device still running.
- A test that runs longer than test-timeout has failed, also when it ends well before the next round, or while a round takes long. Debian's looks only once in a round, and lets that pass.
- No test goes on after watchdog has stopped, and neither does what a test left in its process group. Debian's leaves them running.
- A signal that stops watchdog also counts while a repair that took too long is ended. Debian's goes on to restart the machine.
- A ping of a broadcast address is sent, and passes if any machine answers. Debian's fails with "Permission denied".
- A pidfile that is not a regular file fails its check. Debian's waits for a pipe without an end.
- An old `/var/run/watchdog.pid` whose number now belongs to another program does not keep watchdog from starting.
- allocatable-memory first asks the kernel whether it has that much. Debian's fills the memory, and the kernel may end some other program to make room.
- The programs in `/etc/watchdog.d` run in the order of their names, and a test does not run again while its repair does.
- `-v` twice adds nothing to `-v`.

## Related

[watchdog.conf(5)](watchdog.conf.5.md), [reboot(8)](reboot.md), and [syslogd(8)](syslogd.md)

[Manual page](../../userland/man/pages/man8/watchdog.8) · [All commands](README.md)
