# tcpsvd cases

The daily options are `-c -u -b`. The interface is BusyBox's tcpsvd, as its help and output show it, and
[tcpsvd(8)](https://smarden.org/ipsvd/tcpsvd.8.html).

The reference is BusyBox 1.37.0, the official static build in the pinned image
(`tools/bcapture/linux.Dockerfile`), run only as a black box.

A tcpsvd runs until a signal ends it, so the cases cover the errors before it
listens: a bad port, address, number, and user.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed. The usage cases are manual, because bcapture records no usage
text, and `golden/ORACLE` says what the reference did for each.

## Exceptions

A wrong use prints Wonderland's short message where BusyBox prints its usage,
with the same status 1. `-b` is checked and has no other effect, because std
chooses the length of the queue.

## Host tests

`cargo test -p bu --test servers` runs tcpsvd on loopback, at a port the
kernel picks: the environment, two programs at once, `-C` with its message,
and `-c 1`.
