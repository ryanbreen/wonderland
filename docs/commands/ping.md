<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ping.1. Do not edit it by hand. -->

# ping

Measure echo delivery and delay.

Compared with **GNU Inetutils 2.6**, the version in Debian 13, in all of its [19 test cases](../../userland/ping/suite).

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Access](#access) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

Ask a host four times for an answer.

```sh
ping -c 4 example.com
```

## Usage

```
ping [options] destination ...
ping -6 [options] destination
```

Send ICMP echo requests until interrupted or the count is reached. A reply must carry the identifier of this run and the number of one of the 4096 most recent requests, but it can come from any address, because each host that hears a broadcast answers with its own. A second reply to the same request is marked "(DUP!)" and counted apart. A reply with a wrong checksum counts, with a message on standard error. Several destinations are tried one after another.

When a router or the destination reports an error instead, ping shows the sender and the reason, such as "Time to live exceeded", also with `-q`.

With `-6`, or for a destination with an IPv6 address and no IPv4 address, ping sends ICMPv6 echo requests and takes the options of [ping6(1)](ping6.md).

## Options

- **`-4`**\
  Use IPv4 only.

- **`-6`**\
  Use IPv6 only, with the options of [ping6(1)](ping6.md).

- **`-c`**, **`--count`**\
  Send this many requests, and end when as many replies, duplicates, and errors have come. 0 has no limit.

- **`-d`**, **`--debug`**\
  Turn on debugging of the socket, which Linux allows only to root.

- **`-f`**, **`--flood`**\
  Send the next request when a reply comes, or after ten milliseconds. Each request shows a dot, and each reply takes one away. Not with `-i`.

- **`-i`**, **`--interval`**\
  Allow this many seconds between sends. The default is one second. Fractional seconds down to one millisecond are accepted.

- **`-l`**, **`--preload`**\
  Send this many requests at once first. The one that is due anyway follows at once, and `-c` does not hold any of these back. So `"-c 1 -l 1"` sends two requests and ends with the first reply, and counts the other one as lost, as the reference does.

- **`-n`**, **`--numeric`**\
  Show no names of hosts that report errors.

- **`-p`**, **`--pattern`**\
  Fill the data with these bytes, given as up to 32 hexadecimal digits.

- **`-r`**, **`--ignore-routing`**\
  Send only to a host on a directly attached network.

- **`-R`**, **`--route`**\
  Ask each host on the way to record its address in the header, which has room for nine. The line of a reply with the same addresses as the last one ends with "(same route)". Many routers drop such packets, and macOS drops the ones it gets itself. With `-q` or `-f`, nothing of this is shown.

- **`-t`**, **`--type TYPE`**\
  Send requests of this type: `echo` (the default), `timestamp`, `address`, or `mask`, which is the same as address. The names stand in upper or lower case. The options `--echo`, `--timestamp`, `--address`, and `--mask` do the same.

  A timestamp request shows three times in milliseconds after midnight UT: when it was sent, when it arrived, and when the reply left. A mask request shows the network mask that the first reply gives, and ends there, without totals. Both ignore `-s` and `-p`, show no errors, and need a privileged user.

- **`-T`**, **`--tos`**\
  Set the type of service, from 0 to 255.

- **`--ttl`**\
  Set the time to live, from 1 to 255.

- **`--ip-timestamp=FORMAT`**\
  Ask each host on the way to record its time in the header, alone with `tsonly` (room for nine) or after its address with `tsaddr` (room for four). The number of hosts that found no room follows. A time in angle brackets does not count from midnight UT. `-R` wins over this option.

- **`-v`**, **`--verbose`**\
  Show the identifier of the requests in the heading, the header of the request that each error quotes, the times of `--ip-timestamp` also in hexadecimal, and with `--timestamp` the difference between the last time and the first.

- **`-V`**, **`--version`**\
  Show the version.

- **`-w`**, **`--timeout`**\
  Stop after this many seconds.

- **`-W`**, **`--linger`**\
  Wait at most this many seconds after the final send. The default is ten.

- **`-s`**, **`--size`**\
  Send this many data bytes in addition to the eight-byte header. The default is 56. Sizes below 16 omit timing. The maximum is 65507, and an interface can impose a lower limit.

- **`-q`**, **`--quiet`**\
  Print the heading and summary only.

## Access

The system must allow an ICMP datagram socket or a privileged raw ICMP socket. FreeBSD has only the raw one, so there ping needs root.

## Exit status

A successful run with at least one reply exits with status zero. Other runs exit with status 1, also when one of several destinations does not answer. A run with `--timestamp`, `--address`, or `--mask` exits with status zero also without a reply. An unknown option or a missing argument gives status 64.

## Notes

A reply whose number is not that of a recent request is ignored. The reference shows and counts it.

After an unknown header option in a reply, the reference takes the option's second byte for another option. This ping goes on after the option's end. It looks up the names of the hosts in an option only with `-R` or `--ip-timestamp`.

The reference waits one second longer than `-W` asks for. At the end of `-w`, the reference sends one more request, which it then counts as lost. This ping does not. With `-c`, the reference can also run on after the time of `-w`.

On Linux, an unprivileged user gets the errors from the error queue of an echo socket. Two kinds do not arrive there, so they count only as lost packets: "Frag reassembly time exceeded", and unreachable destinations with a code above 15. The request that an error quotes comes without its IPv4 header, so it is not shown, not even with `-v`, and the length in the line of the error counts 20 bytes for that header.

A mask or a timestamp request of an unprivileged user is refused. The reference tries it on an echo socket, which cannot carry it.

## Related

[ping6(1)](ping6.md), [traceroute(1)](traceroute.md)

[Manual page](../../userland/man/pages/man1/ping.1) · [All commands](README.md)
