<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/klogd.8. Do not edit it by hand. -->

# klogd

Forward kernel messages.

Compared with **sysklogd 1.5.1** in 2 of its [4 test cases](../../userland/klogd/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Write the kernel's messages to a file of their own until klogd is stopped.

```sh
klogd -n -f /var/log/kernel.log
```

## Usage

```
klogd [-n] [-c LEVEL] [-f FILE] [--state CURSOR]
```

Send the kernel's messages to the local log socket, each line with its priority, after the word kernel, and with the kernel's time stamp. `-n` leaves the reader attached. `-c` LEVEL sets the console threshold from 1 to 8.

On Linux, klogd reads `/proc/kmsg`, which gives each line to one reader and once only. So a new start goes on where the last one ended, and [dmesg(1)](dmesg.md) still shows all. Do not run [syslogd(8)](syslogd.md) at the same time without its `--no-klog`, because each would get a part of the lines. A second klogd does not start while one runs. `/run/klogd.pid` has the process ID, where that file can be written. On other systems klogd reads `/dev/kmsg`, writes no such file, and can run more than once.

While the socket is not there, or FILE has no room, klogd on Linux says so once, keeps the lines that it has, takes no more from the kernel, and tries again each second.

`-f` FILE appends records to a file. A dash selects standard output. `--input` `-` reads saved device records one per line.

A level other than 1 through 8 is refused before anything else happens, and the message repeats the value byte for byte.

`--state` CURSOR, with `-f` FILE, follows the kernel's sequenced snapshots in `/proc/kmsg-sequence` instead, four times a second. Each complete line is appended to FILE as `[kernel]` and the line, after a header naming the boot. FILE stays under 256 KiB: it rotates to FILE.1 through FILE.4, and a file from another boot is archived rather than continued. CURSOR records the input offset, the partial line, and the identity and length of each file together, and hard links in the directory .NAME-cursor beside FILE keep those files until a newer cursor is written. On restart, anything appended after the last cursor is truncated and an interrupted rotation is rolled back, so no line is lost or repeated. Lost ring data, long lines, and files changed by others are reported in FILE as `[log]` lines. Run as root, the files belong to group adm with mode 0640. With `--input` SNAPSHOT (a dash for standard input), klogd applies that one snapshot and exits.

## Files

`/proc/kmsg`, `/dev/kmsg`, `/run/klogd.pid`

## Limits

Where klogd reads `/dev/kmsg`, each start sends again all that the kernel still holds, and a line that finds no socket is not sent later.

Lines that klogd has taken from `/proc/kmsg` and not yet passed on, at most 8 KiB, are lost if it ends while it waits. [dmesg(1)](dmesg.md) still shows them.

A line that a program wrote to `/dev/kmsg` keeps its facility, such as user or daemon. The original sends it as kern.info, with the number in front of the text. With `-f`, a line in FILE has its priority and the word kernel too, and the original writes the text alone.

klogd says nothing of its own start and end in the log. It finds no names for addresses in a message, because the kernel does that itself. The options of the original for that, `-i`, `-I`, `-k`, `-p`, and `-x`, and its `-d`, `-o`, `-s`, `-v`, and `-2` are refused.

## Where it works

FreeBSD's syslogd reads the kernel's log itself, so klogd is not supported there, and says so with status 1. With `--input` `-` it reads a saved log from its input.

## Related

[dmesg(1)](dmesg.md), [syslogd(8)](syslogd.md), [logger(1)](logger.md)

[Manual page](../../userland/man/pages/man8/klogd.8) · [All commands](README.md)
