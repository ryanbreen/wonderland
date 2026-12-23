# dnsd cases

The daily options are `-i -p -t`. The interface is BusyBox's dnsd, as its help and output show it. The packets
follow [RFC 1035](https://www.rfc-editor.org/rfc/rfc1035).

The reference is BusyBox 1.37.0, the official static build in the pinned image
(`tools/bcapture/linux.Dockerfile`), run only as a black box.

A dnsd runs until a signal ends it, so the cases cover the errors before it
listens: a bad address, port, and time.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed. The usage cases are manual, because bcapture records no usage
text, and `golden/ORACLE` says what the reference did for each.

## Exceptions

A wrong use prints Wonderland's short message where BusyBox prints its usage,
with the same status 1. An operand is an error, and BusyBox passes over it.
Port 0 lets the system choose, and BusyBox refuses it.

## Host tests

`cargo test -p dnsd` covers the file, answers to A and PTR questions, each
error, `-s`, and packets that are cut short or point to themselves.
`cargo test -p bu --test servers` asks a dnsd on loopback, at a port the
kernel picks.
