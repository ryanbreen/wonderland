# logread cases

The daily options are `-f -F`. The interface is BusyBox's logread, as its help and output show it.

The reference is BusyBox 1.37.0, the official static build in the pinned image
(`tools/bcapture/linux.Dockerfile`), run only as a black box.

The container has no syslogd, so the captured cases cover the missing buffer
under each option.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed. The usage cases are manual, because bcapture records no usage
text, and `golden/ORACLE` says what the reference did for each.

## Exceptions

A wrong use prints Wonderland's short message where BusyBox prints its usage,
with the same status 1. An operand is an error, and BusyBox passes over it.
The buffer is a file that `syslogd -C` writes, not shared memory, so it stays
after syslogd ends (see [syslogd(8)](../../man/pages/man8/syslogd.8)).

## Host tests

`cargo test -p bu-syslog` covers the buffer: order, a full buffer, a line that
is too long, a new buffer in place of the old one, and a file that isn't one.
