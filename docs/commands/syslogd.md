<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/syslogd.8. Do not edit it by hand. -->

# syslogd

Write the messages of the system log where they belong.

Compared with **GNU Inetutils 2.6**, the version in Debian 13, in 7 of its [9 test cases](../../userland/syslogd/suite).

> [!NOTE]
> See [Differences](#differences) for what is missing or different.

**On this page:** [Usage](#usage) · [Options](#options) · [Rules](#rules) · [The journal](#the-journal) · [The kernel](#the-kernel) · [Other hosts](#other-hosts) · [Signals](#signals) · [Exit status](#exit-status) · [Differences](#differences) · [Files](#files) · [Related](#related)

## Usage

```
syslogd [OPTION]...
```

Take the messages that programs send to the log's socket, that the kernel writes, and, with `-r`, that other hosts send. The rules say which message goes to which file, pipe, user, or host. A line has the time, the name of the host, and the message.

The program goes to the background once it listens, and its exit status tells whether that worked. Its current directory is then /. It writes a line when it starts, when it reads its rules again, and when a signal ends it. On Breenix, init starts it with the system.

A name that a message needs, or an address that a rule names, is looked up apart from the rest, so a slow name server delays only the messages of that host.

## Options

- **`-n`**, **`--no-detach`**\
  Stay in the foreground.

- **`-d`**, **`--debug`**\
  Show the rules, and each message with the places that it goes to, on standard output. Stay in the foreground.

- **`-f`**, **`--rcfile=FILE`**\
  Read the rules from FILE, not from `/etc/syslog.conf`. It is an error if FILE is not there.

- **`-D`**, **`--rcdir=DIRECTORY`**\
  Read more rules from each file in DIRECTORY, in the order of their names, not from those in `/etc/syslog.d`. What cannot be read is told in the log, and the other rules hold.

- **`-p`**, **`--socket=FILE`**\
  Listen on this socket, not on the system's, which is `/run/log` on Breenix, `/dev/log` on Linux, and `/var/run/syslog` on macOS.

- **`-a SOCKET`**\
  Listen on this socket too. The option can come more than once.

- **`--no-unixaf`**\
  Listen on no socket of the file system.

- **`--no-klog`**\
  Leave the kernel's messages out.

- **`-r`**, **`--inet`**\
  Take messages from other hosts over UDP. The network has no proof of who sent a message, so anybody who can reach the port can write to the log.

- **`-b`**, **`--bind=ADDRESS`**\
  Listen on this address or host name only.

- **`-B`**, **`--bind-port=PORT`**\
  Listen on this port, a number or the name of a service, not on 514.

- **`-4`**, **`--ipv4`**\
  Listen with IPv4. This is the default.

- **`-6`**, **`--ipv6`**\
  Listen with IPv6.

- **`--ipany`**\
  Listen with both.

- **`-h`**, **`--hop`**\
  Send the messages of other hosts on to the hosts that the rules name. Without this they stay here. A message that is sent on does not name the host it came from first.

- **`--no-forward`**\
  Send no message to another host.

- **`-l HOSTS`**\
  Write only the first part of the names of these hosts.

- **`-s DOMAINS`**\
  Leave these domains out of the names of hosts. HOSTS and DOMAINS are lists with colons between the names, and both options can come more than once.

- **`-T`**, **`--local-time`**\
  Write the time at which a message arrived, not the time that it carries.

- **`-m`**, **`--mark=MINUTES`**\
  Write a line `-- MARK --` every so many minutes where the rules send the facility mark and nothing else was written for half of that time. The default is 20, and 0 turns it off.

- **`-S`**, **`--sync`**\
  Bring each line to the disk before the next one.

- **`--journal=DIR`**\
  Keep each message in the journal in DIR too, whatever the rules say. This is done in `/var/log/journal` by itself on Breenix when the program listens on the system's socket.

- **`-P`**, **`--pidfile=FILE`**\
  Write the process ID to FILE, not to `/run/syslog.pid`. macOS has no default. The file goes when the program ends. It is an error if FILE cannot be written, but not on a full disk.

- **`--input -`**\
  Route the lines of standard input through the first socket, and end. With `-r` each line goes through the UDP port, to 127.0.0.1 if no address is given, and counts as a message from that host; `-B` 0 takes a free port. This is our own option, to try rules out.

- **`-?`**, **`--help`**, **`--usage`**\
  Show the options.

- **`-V`**, **`--version`**\
  Show the version.

## Rules

A line has a selector and a destination with blanks between them. A backslash at the end goes on with the next line, and # starts a comment.

A selector is a list of facilities with commas, a dot, and a level, which stands for itself and all that are more urgent. = before the level takes only that one, ! excludes it and the more urgent ones, != excludes only that one, \* takes all, and none takes nothing. Semicolons separate selectors, and a later one changes what an earlier one said. The facility mark is for marks.

A line of ! and the name of a program starts a block: the rules below it are for the messages that start with that name. The name ends at a blank or a comma, and what follows it is not read. !\* ends the block, and #! means the same as !. A line that is not a rule is named in the log and on standard error with its number and skipped, and the other rules hold.

Without `/etc/syslog.conf` and with nothing in the directory, everything goes to `/var/log/messages`.

### Destinations

- **`/FILE`**\
  Add the lines to a file. It is made, with the mode 0640, when the rules are read. With a dash in front, `-S` does not hold for it. In every destination, a control character of a message appears as `^X`, except for a tab and the byte 127, which reach the file unchanged, as in the original. A line end or a zero byte inside a message appears as a blank.

- **`|PIPE`**\
  Write the lines to a named pipe. A line for which there is no pipe, no reader, or no room is lost. Nothing is said about a pipe that is missing or that nobody reads, as with `/dev/xconsole` before xconsole starts.

- **`@HOST`**\
  Send the messages to port 514 of a host. Up to 1024 messages, and 1 MiB of them, wait for a host that has no address yet, and it is looked up again every 30 seconds. The log says when messages beyond that are dropped, and how many did not reach the host: when others go out again, and when the program ends. A host with an address is looked up again too, when a message comes 30 seconds or more after the last time, so that messages follow it to a new address. Until there is an answer, and if there is none, they go to the old one. An IPv4 address is preferred.

- **`USER,USER...`**\
  Write the lines to the terminals of these users. \* is for everybody who is logged in. The byte 127 appears as `^?`, and the control characters from 0x80 to 0x9f appear as M-^X, here and in a terminal that a /FILE rule names, so that a message cannot act on a terminal.

- **`-`**\
  Write only the text of the messages to standard output. This is our own, for `--input`.

### Repeated messages

When a destination gets the same message again and again, only the first is written at once. The copies are counted for 30 seconds, and then for 60 seconds at a time, or until another message comes. Then the line is `last message repeated N times`, or the message itself if there was only one copy. For another host, a message with another priority is no copy, because the priority is sent too.

### A full disk

When there is room for a part of a line only, that part stays in the file on a line of its own, because other programs can write there too. The error is told once, where it can be. When there is room again, the next line comes after one that says that messages are missing there. A socket that could not be made at the start is tried again every 30 seconds. The journal of the system's socket and the file with the process ID come after it, so they are never those of a second syslogd that has no socket.

## The journal

[journalctl(1)](journalctl.md) reads the journal, and nothing else writes it. The folder has the mode 0750 and the group adm, and its files 0640. An entry has a number that only goes up, the start of the system that it belongs to, the time since that start, the time of the clock, the process and the user that the kernel names as the sender, the service that init says the process is of, and the message with the name and the process ID that it gives itself. On a kernel that names no sender those fields stay empty.

The name of a file has the number of its first entry. A file ends at 4 MiB, and each start of the program begins a new one. It is made once, and never written again after the next one is there. The oldest ones go before all together would have more than 64 MiB. When an entry cannot be written, as on a full disk, the next one that can says how many are missing. Only one syslogd writes to a folder: a second one says that, and goes on without a journal.

## The kernel

On Linux the program reads `/proc/kmsg` if it may, and writes each line after the word vmunix. Each line is given to one reader only, so do not run [klogd(8)](klogd.md) at the same time, or use `--no-klog`. On other systems [klogd(8)](klogd.md) brings the kernel's messages.

## Other hosts

A message from the network is written with the name of its host, or with the address if there is none. Names are remembered for ten minutes. While a name is looked up, up to 1024 messages wait, for all hosts together; the ones beyond that have the address.

## Signals

HUP reads the rules again, and the next entry begins a new file of the journal, as journalctl `--rotate` asks. If a file cannot be read, the old ones hold. TERM, INT, and QUIT end the program after it wrote what it holds back.

## Exit status

0 when a signal ended the program, and 64 for an error in the options, the rules' files, or the sockets.

## Differences

GNU Inetutils differs in these points. It sends to other hosts only with `-r`. It goes on without a socket or an address that it cannot use, and removes a plain file that is in the socket's place. It counts copies for another host whatever their priority, so an error can go unseen among them, and it writes control characters from 0x80 to 0x9f, and the byte 127, to a terminal as they came. It cuts a message off after 1024 bytes. Ours ends with an error, but not on a full disk, and removes only a socket that nobody listens on. It goes on without the FILE of `-f`. Without rules, its errors go to the console and its emergencies to everybody. It makes files that all may read. It takes any 16 characters in the form of a time for one; ours wants the name of a month and digits. It turns `-d` on and off with the signal USR1, which ends ours, and shows other lines for it.

## Files

`/etc/syslog.conf`, `/etc/syslog.d`, `/run/syslog.pid`, `/var/log/journal`

## Related

[klogd(8)](klogd.md), [journalctl(1)](journalctl.md), [logger(1)](logger.md), [logrotate(8)](logrotate.md)

[Manual page](../../userland/man/pages/man8/syslogd.8) · [All commands](README.md)
