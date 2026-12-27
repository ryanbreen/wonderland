<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/tracepath.8. Do not edit it by hand. -->

# tracepath

Find the path MTU and the hops to a host.

Compared with **iputils 20240905**, the version in Debian 13, in all of its [8 test cases](../../userland/tracepath/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
tracepath [-4 | -6] [-bn] [-l LENGTH] [-m HOPS] [-p PORT] HOST[/PORT]
```

`tracepath` lists the routers on the way to a host, and finds the path MTU: the largest packet that every link on the way takes whole. It needs no privileges on Linux and Breenix.

It sends UDP datagrams that may not be split. Each goes one hop further than the last one, and to the next port, so that an answer tells which datagram it is about. A router where a datagram dies reports that, and the port that nobody listens on answers for the host. A router with a link that is too small for the datagram reports the size that fits, and the next datagrams have that size. Each hop gets up to three datagrams, and one second for each.

## Options

- **`-4`**\
  Use IPv4 only.

- **`-6`**\
  Use IPv6 only. Without either option, `tracepath` uses the first address of the host that this system has a route to, IPv6 before IPv4.

- **`-b`**\
  Show both the name and the address of each hop. With `-n`, the address comes first.

- **`-l LENGTH`**\
  Start with packets of this many bytes, headers included, instead of 65535 for IPv4 or 128000 for IPv6. It has to be more than the headers: 28 bytes for IPv4, and 48 for IPv6.

- **`-m HOPS`**\
  Go no further than this many hops, up to 255. The default is 30.

- **`-n`**\
  Show addresses, and look up no names.

- **`-p PORT`**\
  Start with this destination port. The default is 44444. `HOST/PORT` does the same without the option.

- **`-h`**, **`--help`**\
  Show a summary of the options.

- **`-V`**, **`--version`**\
  Show the version.

## Output

```
 1?: [LOCALHOST]                      pmtu 1500
 1:  r1.example                                            0.411ms
 2:  r1.example                                            0.390ms pmtu 1480
 2:  r2.example                                          123.514ms asymm  3
 3:  www.example                                         124.002ms reached
     Resume: pmtu 1480 hops 3 back 3
```

The number is the hop limit of the datagram. A question mark after it says that no answer from the network gave it. Then comes the hop that answered: `[LOCALHOST]` for this system, which did not send the datagram, or `???` when no name server can tell the name of the address. An address without a name is shown as it is. The time is from the datagram to its answer. What follows it is one of these:

- **`pmtu N`**\
  The next link takes packets of at most N bytes.

- **`asymm N`**\
  The answer seems to have come back over another number of hops. This is a guess from its time to live.

- **`reached`**\
  The port is closed, so this is the host, or a firewall on the way that answers for it. The address tells which.

- **`!N`**, **`!H`**, **`!P`**, **`and !A`**\
  The network cannot be reached, the host cannot be reached, the protocol is refused, and an administrator forbids it.

The last line has the path MTU, the number of hops, and the guess about the way back. `no reply` is a hop that did not answer. `send failed` says that this system could not send, for example because it has no route.

## Exit status

0 when the walk ended, whether it reached the host or not. 1 for a bad argument, or a host without an address. 2 for both `-4` and `-6`. 255 for an unknown option, or without a host.

## Limits

macOS and FreeBSD do not say which size they allow when they refuse one. `tracepath` then tries sizes with a few datagrams to the discard port. FreeBSD lets only root receive the reports of routers.

Ports are not counted past 65535. A walk that needs more of them ends with `send failed`, as that of `iputils` does.

A host that answers only the datagram that found a smaller size is walked past, also as with `iputils`, and the last line still has its number of hops.

The end of a path that is wrong is shown as `iputils` does: the exit status is 0 all the same.

A name server that says nothing costs up to 5 seconds for each row. When a router reports that it cannot be reached, the next one is asked at once, and without another the row has ???. Routers limit how many reports they send, and one that is left out costs the same 5 seconds, as with `iputils`.

The address of a link, as in fe80::1, is shown without the interface that iputils puts after it.

## Related

[ping(8)](ping.md), [traceroute(1)](traceroute.md)

[Manual page](../../userland/man/pages/man8/tracepath.8) · [All commands](README.md)
