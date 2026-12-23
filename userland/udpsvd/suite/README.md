# udpsvd cases

The daily options are `-c -u`. The interface is BusyBox's udpsvd, as its help and output show it, and
[udpsvd(8)](https://smarden.org/ipsvd/udpsvd.8.html). udpsvd is tcpsvd under
another name.

The reference is BusyBox 1.37.0, the official static build in the pinned image
(`tools/bcapture/linux.Dockerfile`), run only as a black box.

A udpsvd runs until a signal ends it, so the cases cover the errors before it
listens: a bad port, address, number, and user.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed. The usage cases are manual, because bcapture records no usage
text, and `golden/ORACLE` says what the reference did for each.

## Exceptions

A wrong use prints Wonderland's short message where BusyBox prints its usage,
with the same status 1. tcpsvd's `-C` and `-b` are errors here.

## Host tests

`cargo test -p bu --test servers` runs udpsvd on loopback, at a port the
kernel picks: two clients, each with a program of its own, and later datagrams
that reach the same program. `cargo test -p bu-sys udp` covers the sockets
that share the port.
