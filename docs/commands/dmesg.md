<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/dmesg.1. Do not edit it by hand. -->

# dmesg

Read kernel messages or change console logging.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 38 of its [45 test cases](../../userland/dmesg/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: only files (`-F`) · FreeBSD: yes · Breenix: yes

## Examples

Show the errors and worse of the kernel, with readable times.

```sh
dmesg -T -l err+
```

## Usage

```
dmesg [OPTION]...
```

Print stored messages. Use `-w` to continue with new messages or `-W` to wait for new messages alone.

## Options

- **`-k`**, **`-u`**, **`-f LIST`**, **`-l LIST`**\
  Select kernel or userspace records, facilities or severity levels. err+ includes more severe messages and +err includes less severe ones. The facilities are kern, user, mail, daemon, auth, syslog, lpr, news, uucp, cron, authpriv, ftp, res0 to res3, and local0 to local7.

- **`--since TIME`**, **`--until TIME`**\
  Bound the report. TIME has the forms that [last(1)](last.md) lists, or is @ and the seconds since 1970.

- **`-T`**, **`-e`**, **`-d`**, **`-t`**, **`--time-format FMT`**\
  Show local time, relative time, gaps or no time. Repeat `--time-format` to combine raw, ctime, reltime, iso, and delta; notime is the same as `-t`.

- **`-H`**, **`-P`**, **`-L`**\
  Use human-readable times with terminal colors and paging, bypass the pager or select `--color=auto`, always or never. The time, the name in front of a message, alerts, critical messages, errors, warnings, and the reports of segmentation faults have colors of their own. The files dmesg.enable, dmesg.disable, enable, and disable of terminal-colors.d(5) are read. The colors in a dmesg.scheme file are not.

- **`-x`**, **`-r`**, **`-p`**, **`-J`**\
  Decode facility and level, retain numeric priorities, prefix continuation lines or emit JSON. `--noescape` allows terminal escapes through.

- **`-F FILE`**, **`-K FILE`**, **`-S`**, **`-s SIZE`**\
  Read saved syslog text, NUL-separated device records or the syslog interface. Its read limit has a 4096 byte minimum and is ignored for `-c`.

- **`-c`**, **`-C`**, **`-D`**, **`-E`**, **`-n LEVEL`**\
  Read then clear, clear without reading, silence console logging, restore it or set its threshold by level name or number from 1 through 8.

## Notes

Messages are read from `/dev/kmsg`. Where that file is missing or may not be read, as in most containers, they come from the syslog interface, as with `-S`. That interface cannot wait: `-w` and `-W` then print the messages there are, old ones included, and end. `-p`, and `-r` together with a choice of messages, need the file. On Linux, reading the log may be left to root.

Where the kernel says which thread or processor wrote a message, that comes after the time in brackets, T and a number for a thread and C and a number for a processor, and `-J` has it as "caller". In syslog text, other words in brackets there that begin with a space, T, or C are taken for the same. Unlike the original, a message that has nothing else keeps them.

An empty message has its time as others do, and `-J` has it too. The original prints an empty line for it, and leaves it out of `-J`.

## Where it works

On FreeBSD the messages come from the variable kern.msgbuf of sysctl(3). The kernel there writes the time of a message only while kern.msgbuf\_show\_timestamp is 1 or 2, and by default it is 0. A line without a time is shown without one, and counts for `--since` and `--until` as written with the line before it. If no line has a time, the options that ask for one are refused: `-T`, `-e`, `-d`, `--time-format`, `--since`, and `--until`. `-H` then gives colors and pages alone. `-w` and `-W` are always refused. A message that a program wrote has its priority, and one of the kernel's own counts as kern.info. Root can clear the log with `-C` and `-c`. The kernel has no way to read the log and clear it in one step, so a message that comes in the moment between the two is cleared, and `-c` does not show it. The level of the console, with `-n`, `-D`, and `-E`, cannot be set.

macOS gives its log to log(1) alone, so dmesg only reads files there.

## Related

[sysctl(8)](sysctl.md)

[Manual page](../../userland/man/pages/man1/dmesg.1) · [All commands](README.md)
