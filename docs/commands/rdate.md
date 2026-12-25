<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/rdate.8. Do not edit it by hand. -->

# rdate

Set the system clock from a network server.

Compared with **rdate 1.11**, the version in Debian 13, in all of its [17 test cases](../../userland/rdate/suite).

## Usage

```
rdate [-46acnpsuv] [-b sec] [-o port] [-t msec] host
```

Ask *host* for the time, set the system clock to it, and print it in the zone of `TZ`. Without `-n` the question goes over TCP with the time protocol of RFC 868, whose answers have whole seconds. Setting the clock needs the privilege to do so, and `-p` does not. Only use a server and a network that you trust: neither protocol proves who answered. When a host has more than one address, the first that gives a good answer counts, and with `-n` each problem on the way is printed.

## Options

- **`-4`**\
  Use IPv4 only.

- **`-6`**\
  Use IPv6 only. The later of `-4` and `-6` counts.

- **`-a`**\
  Move the clock gradually, with adjtime(2) or its counterpart in adjtimex(2), and print how far it has to move. The system does this slowly: a large change can take days.

- **`-b sec`**\
  Do as `-a` does when the clocks are at most *sec* seconds apart, and set the clock at once when they are further apart. A part of a second does not count when the clock moves ahead, and counts as a whole one when it moves back. This goes before `-a`. 0 is the same as no `-b`.

- **`-c`**\
  Add the leap seconds up to that time, which Unix time leaves out. They come from `/usr/share/zoneinfo/right/UTC`. Without that file, print a warning and add none.

- **`-n`**\
  Ask with SNTP, RFC 5905, over UDP. See below.

- **`-o port`**\
  Ask this port, not port 37, or 123 with `-n`.

- **`-p`**\
  Print the time and leave the clock alone.

- **`-s`**\
  Print nothing but errors, even with `-v`.

- **`-t msec`**\
  Leave the clock alone, and exit with status 2, when the whole exchange took more than this many milliseconds. 0 is no limit.

- **`-u`**\
  Ask with RFC 868 over UDP.

- **`-v`**\
  Also print how far the clock has to move, in seconds. With `-b`, say in which of the two ways.

- **`--help`**\
  Show a summary of the options.

- **`--version`**\
  Show the version.

## SNTP

Each reply has to carry the random number of its request, come from a synchronized server of stratum 1 to 14, and hold the times at which the server got the request and answered it. Another is rejected with a message. The first reply that took under a tenth of a second counts. When none does, the quickest of 25 counts. A reply has 0.6 seconds to arrive, all of them from one address have 15 seconds, and the 26th that is rejected or lost ends the attempt there.

## Exit status

0 when the clock was set, or its time printed with `-p`, 2 when `-t` stopped it, and 1 after another problem.

## Notes

Both protocols count seconds in 32 bits, and the count starts again in February 2036. A count that stands for a time before 1970 is read as one after that date. Debian's rdate does this with RFC 868 only, and with `-n` sets the clock to a time before 1970.

Debian's rdate waits without end for an RFC 868 server that does not answer, and this one goes on to the next address after 5 seconds, or stops. It also goes on when an address sends no whole answer, where Debian's stops. Debian's reads a value of `-b`, `-o`, or `-t` that is no number, or no port, as another number. This one refuses it.

A server that wants no more requests answers with stratum 0 and a code, such as RATE or DENY. This command shows the code and asks that address no more, and rejects a reply that does not say when the request arrived. Debian's rdate takes the time from both.

## Related

[date(1)](date.md), adjtime(2), [ntpd(8)](ntpd.md)

[Manual page](../../userland/man/pages/man8/rdate.8) · [All commands](README.md)
