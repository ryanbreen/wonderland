# fakeidentd cases

The daily options are `-i -f -b`. The interface is BusyBox's fakeidentd, as its help and output show it, and
[RFC 1413](https://www.rfc-editor.org/rfc/rfc1413).

The reference is BusyBox 1.37.0, the official static build in the pinned image
(`tools/bcapture/linux.Dockerfile`), run only as a black box.

The cases run `-i`, as inetd does: the default name and a given one, a second
line that gets no answer, and a query without its line end.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed. The usage cases are manual, because bcapture records no usage
text, and `golden/ORACLE` says what the reference did for each.

## Exceptions

A wrong use prints Wonderland's short message where BusyBox prints its usage,
with the same status 1. A second name is an error, and BusyBox passes over it.
`-b` also takes a port, so that a test can let the kernel pick one, and `-f`
says where fakeidentd listens.

## Host tests

`cargo test -p bu --test servers` asks a fakeidentd on loopback, and checks
that one in the background still reports a port in use.
