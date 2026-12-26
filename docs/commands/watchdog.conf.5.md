<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/watchdog.conf.5. Do not edit it by hand. -->

# watchdog.conf

The settings of watchdog.

**On this page:** [Examples](#examples) · [Description](#description) · [Rounds and log](#rounds-and-log) · [Device](#device) · [Load and memory](#load-and-memory) · [Temperature](#temperature) · [Files, processes, and network](#files-processes-and-network) · [Tests and repairs](#tests-and-repairs) · [Restart](#restart) · [Related](#related)

## Examples

Feed the device, and restart the machine when the load stays above 24 or the web server is gone and cannot be started again:

```
watchdog-device = /dev/watchdog
interval = 10
max-load-1 = 24
pidfile = /run/nginx.pid
repair-binary = /usr/local/sbin/restart-nginx
```

## Description

Each line of `/etc/watchdog.conf` has a name, an equals sign, and a value. A number sign at the start of a line or after a blank starts a comment. yes and no may be in capitals. A name that watchdog does not know, or a value that is no number where one belongs, is logged, and the line does nothing. The file has at most 1 MiB.

Without a setting, watchdog checks only that one more file can be opened, and feeds no device.

## Rounds and log

- **`interval = SECONDS`**\
  The time between two rounds. The default is 1.

- **`verbose = NUMBER`**\
  1 is `-v`, and 0 takes back a `-v` of the command line.

- **`logtick = ROUNDS`**\
  With `-v`, log what the checks find only in every ROUNDS-th round. The default is 1. Failures are always logged.

- **`log-dir = DIRECTORY`**\
  Where the output of tests and repairs goes. The default is `/var/log/watchdog`.

- **`realtime = yes`**\
  Stay in memory, and run before the ordinary processes. The default is no.

- **`priority = NUMBER`**\
  The real-time priority, from 1 to 99. The default is 1.

## Device

- **`watchdog-device = FILE`**\
  The device to feed, which is `/dev/watchdog` on most machines. It has to be a character device. The default is none.

- **`watchdog-timeout = SECONDS`**\
  How long the device waits for food before it resets the machine. The default is 60.

- **`watchdog-refresh-use-settimeout = auto | yes | no`**\
  Feed the device by setting its timeout again. auto does so for the IT87 driver, which needs it.

- **`watchdog-refresh-ignore-errors = yes`**\
  Go on when the device cannot be fed. The default is no.

- **`heartbeat-file = FILE`**\
  Write the time of each feeding to FILE, which has to be a regular file or a new one.

- **`heartbeat-stamps = NUMBER`**\
  How many of those times FILE keeps. The default is 300.

## Load and memory

0 turns each of these off, and is the default.

- **`max-load-1 = LOAD`**, **`max-load-5 = LOAD`**, **`max-load-15 = LOAD`**\
  The highest load average over 1, 5, and 15 minutes, as a whole number. If only the first is set, the second is three quarters of it, and the third is half of it.

- **`min-memory = PAGES`**\
  The least memory that is free or in the caches.

- **`allocatable-memory = PAGES`**\
  How much memory a program must be able to get. watchdog takes that much for a moment.

- **`max-swap = PAGES`**\
  The most swap that may be in use.

A page is 4096 bytes on x86-64. On ARM64 it is 65536, as in Debian's watchdog, whatever the kernel uses. watchdog logs the size when it starts.

## Temperature

- **`temperature-sensor = FILE`**\
  A file with a temperature in thousandths of a degree Celsius, such as a `temp1_input` below `/sys/class/hwmon`. This can be given many times. A sensor that cannot be read at the start is left out.

- **`max-temperature = DEGREES`**\
  At this many degrees Celsius, the machine is powered off. The default is 90. A warning is logged above 90, 95, and 98 percent of it.

- **`temp-power-off = no`**\
  Halt a machine that is too hot, so that Ctrl-Alt-Del can restart it, rather than power it off.

## Files, processes, and network

Each of these can be given many times, except change and ping-count.

- **`file = FILE`**\
  FILE has to be there. If the file system does not answer in five seconds, that is a failure too.

- **`change = SECONDS`**\
  The file on the last file line has to change at least this often.

- **`pidfile = FILE`**\
  The process whose PID is in FILE has to be there. A FILE that is empty or holds no number passes, as it does for Debian's watchdog.

- **`ping = ADDRESS`**\
  This IPv4 address has to answer. A broadcast address passes if any machine answers, where Debian's watchdog fails, because the kernel refuses to send its request. A name is refused.

- **`ping-count = NUMBER`**\
  How many requests to send in an interval before an address counts as silent. The default is 3.

- **`interface = NAME`**\
  This interface has to receive something in each round. One that is not there passes.

## Tests and repairs

- **`test-binary = PROGRAM`**\
  Run PROGRAM as a test. This can be given many times.

- **`test-timeout = SECONDS`**\
  How long a test may take before it is killed and has failed. The default is 60, and 0 is no limit.

- **`test-directory = DIRECTORY`**\
  Where the tests are that bring their own repair. The default is `/etc/watchdog.d`.

- **`repair-binary = PROGRAM`**\
  Run PROGRAM when a check fails, before the machine is restarted. The default is none.

- **`repair-timeout = SECONDS`**\
  How long a repair may take. The default is 60, and 0 is no limit. The device is fed all the while, also without a limit, where Debian's watchdog would let the machine be reset.

- **`retry-timeout = SECONDS`**\
  How long a check may fail before that counts. The default is 60, and 0 acts at once.

- **`repair-maximum = NUMBER`**\
  How many repairs in a row may report success while the check still fails. The default is 1. After each, the check gets retry-timeout again. 0 is no limit, and the repair then runs in every round until the check passes.

- **`softboot-option = yes`**\
  The same as retry-timeout = 0.

## Restart

- **`admin = ADDRESS`**\
  Who gets a mail before the machine goes down. The default is root. An empty value sends none.

- **`sigterm-delay = SECONDS`**\
  How long the processes get to end after SIGTERM. The default is 5, and the least is 2.

- **`log-killed-pids = yes`**\
  Write the processes that the restart ended to killall5.log in log-dir. `-v` does so too.

## Related

[watchdog(8)](watchdog.md)

[Manual page](../../userland/man/pages/man5/watchdog.conf.5) · [All commands](README.md)
