<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/logger.1. Do not edit it by hand. -->

# logger

Send messages to the system log, a log server, or the journal.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [25 test cases](../../userland/logger/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **Limits:** An entry for the journal must fit into one datagram, which is about 200 KiB on Linux. A longer one is refused.

## Examples

Send the output of a build to the system log, with a name.

```sh
make 2>&1 | logger -t build -p local0.info
```

Send a message to another host over TCP.

```sh
logger -n log.example.org -T --octet-count "backup done"
```

## Usage

```
logger [OPTION ...] [MESSAGE ...]
```

Join the words of MESSAGE with spaces and log them, or log each line of standard input. A line that is longer than the limit becomes several messages. A word that does not fit into a message starts another one, and a word longer than the limit is cut there.

The messages go to the log socket of this system in its own form, or with `-n` to a server in the form of RFC 5424. The options follow logger of util-linux.

## Options

- **`-t`**, **`--tag TAG`**\
  Name the program that the message is from. The default is the user's name. The form of RFC 5424 allows 48 bytes.

- **`-p`**, **`--priority PRIORITY`**\
  Set the priority, as FACILITY.LEVEL, as LEVEL, or as a number. The default is user.notice. Messages of the facility kern get the facility user.

- **`--prio-prefix`**\
  Take the priority from the start of each line that has one, such as \<14>. The number is eight times the facility plus the level. A number below eight has no facility, and gets that of `-p`. Other lines have the priority of `-p`.

- **`-i`**, **`--id[=ID]`**\
  Add the process ID of logger, or this one.

- **`-f`**, **`--file FILE`**\
  Read the lines of FILE. With a message, the file is not read.

- **`-e`**, **`--skip-empty`**\
  Leave empty lines out.

- **`-S`**, **`--size SIZE`**\
  Set the limit for the text of a message. The default is 1KiB. K, M, and G stand for powers of 1024, and KB, MB, and GB for powers of 1000. The original takes zero too, and then writes empty messages without an end.

- **`-s`**, **`--stderr`**\
  Write each message to standard error too, as it is sent.

- **`--no-act`**\
  Do everything but send the messages. The log must be there all the same, unless `--socket-errors=off` is given.

- **`-u`**, **`--socket SOCKET`**\
  Write to this socket. Datagrams are tried first, and then a stream.

- **`--socket-errors on|off|auto`**\
  Choose whether a socket that cannot be opened is an error. With auto, as by default, it is one with `-s` or `--no-act`, and on a system that runs systemd. Otherwise the messages are lost without a word.

- **`-n`**, **`--server HOST`**\
  Send to the log server on HOST, with UDP (RFC 5426), or with TCP if UDP cannot be used.

- **`-P`**, **`--port PORT`**\
  Use this port or service. The default is syslog for UDP and syslog-conn for TCP, which are the ports 514 and 601 where `/etc/services` does not name them. A service that has only a TCP port needs `-T`. Without it, the name is an error, as with the original.

- **`-d`**, **`--udp`**\
  Use only UDP, or only datagrams for a socket.

- **`-T`**, **`--tcp`**\
  Use only TCP, or only a stream for a socket. A line end follows each message, and one inside a message is sent as a space. The original sends it as it is, so there a text that somebody else chose can forge further messages.

- **`--octet-count`**\
  Put the length of each message and a space before it, and no line end after it (RFC 6587).

- **`--rfc3164`**\
  Use the older form, with the time and the name of this host without its domain.

- **`--rfc5424[=LIST]`**\
  Use the form of RFC 5424. LIST has commas between its words: notime leaves the time out, nohost the name of the host, and notq what is known of the clock. A word that is none of these is named on standard error and left out. What is known of the clock is whether a time server sets it, and then by how many microseconds it can be wrong.

- **`--msgid ID`**\
  Set the message ID. It has no space.

- **`--sd-id ID`**\
  Start an element of structured data. ID is timeQuality, origin, meta, or a name, @, and the number of an enterprise. An element without a parameter is not sent.

- **`--sd-param NAME="VALUE"`**\
  Add a parameter to the element before it. In VALUE a backslash stands before each quotation mark, bracket ], and backslash. The quotation marks are part of the option, so a shell needs others around them.

The other forms ignore `--msgid`, `--sd-id`, and `--sd-param`, as the original does.

- **`--journald[=FILE]`**\
  Write one entry to the journal of systemd. Its fields are the lines of FILE or of standard input up to an empty line, each as `NAME=VALUE`. The lines of several MESSAGE fields become one message. Other options, except `-s` and `--no-act`, change nothing about the entry.

## Errors

When the log goes away between two messages, logger opens it again. A message that it cannot send then is named on standard error, the next ones are tried, and the exit status is 1 at the end. The original loses one message each time, and ends with 0. With `--socket-errors=on` the first such error ends the program. A server gives no answer to a message, so one that is on its way when a server on TCP stops can be lost.

Without a journal, `--journald` is an error. The original ends with 0 and drops the entry.

## Where it works

macOS has no logging socket for this use. Without `-u` and `-n`, logger hands the message to syslog(3) there, as Apple's own logger does. Read it with log(1). The log shows neither the tag nor the ID of `-i` or `--id`, and keeps messages below notice for a short time only: log show needs `--info` or `--debug` for those.

## Related

[syslogd(8)](syslogd.md), [klogd(8)](klogd.md)

[Manual page](../../userland/man/pages/man1/logger.1) · [All commands](README.md)
