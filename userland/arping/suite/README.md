# arping cases

The daily options are `-c -w -I -f -q -D`. Full coverage adds `-b -U -A -i -s
-V -h`. See [arping(8)](https://man7.org/linux/man-pages/man8/arping.8.html)
and [packet(7)](https://man7.org/linux/man-pages/man7/packet.7.html).

The reference is iputils 20240905's arping in the pinned Debian image
(`tools/bcapture/linux.Dockerfile`). The image copies the binary without its
file capability, which a container with no-new-privileges refuses to run.
The capture container has no network, and a packet socket needs CAP_NET_RAW,
so the suite pins what arping does without one: each mode and option set
fails at `socket: Operation not permitted` with status 2, before it looks at
the target or the device, and the option checks (a bad count, a count of
zero, a negative deadline, a fractional interval, and an interval out of
range) exit with 1. All targets are loopback.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed. bcapture records the reference's `socket: Operation not
permitted` for these cases (`tools/bcapture/README.md`), because the refusal
is the behavior the case pins. macOS and FreeBSD have no packet(7) sockets,
so `hosts.tsv` declares the `refused` cases unsupported there.

## Host tests

The host tests (`cargo test -p arping`) run arping over a fake network to
cover what the container cannot: probes switching to unicast after the first
reply, the ARP request's fields, `-b`, `-q`, `-f`, `-w` with and without
`-c`, a deadline shorter than the interval, no reply, `-D` (from 0.0.0.0,
succeeding on silence), `-U` and `-A`, a source that is not ours, the device
the route picks, the routing table's choice of link (a subnet reached
through a second interface's secondary address, the longest prefix, the
metric, and a route that is down), devices that are down or cannot do ARP,
name resolution before the device check, an interrupt, the option values,
the usage mistakes, `--help` and `--version`, and inet_aton's address forms.

The reference has no `--help` or `--version`. This arping adds them, as the
conventions ask: each writes to standard output and exits with 0. Its `-h`
keeps the reference's usage on standard error and status 2.

When the route to the target cannot be read, this arping says so in its own
words; the reference reports its netlink request's failure. On Breenix,
arping needs root-only AF_PACKET sockets.
