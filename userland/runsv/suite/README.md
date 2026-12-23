# runsv cases

It has no options. The interface is [runsv(8)](https://smarden.org/runit/runsv.8.html).

The reference is runit 2.2.0-3, the Debian package in the pinned image
(`tools/bcapture/linux.Dockerfile`), run only as a black box.

A runsv runs until it is told to end. Each `./run` in the fixture first writes
`x` to its own `supervise/control`, so the case ends after one round. The
cases cover `./run`, the arguments of `./finish` after an exit and after a
signal, both output streams, and a missing directory.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed. The usage cases are manual, because bcapture records no usage
text, and `golden/ORACLE` says what the reference did for each.

## Exceptions

The diagnostics follow the reference: `runsv NAME: LEVEL: WHAT: REASON`, the
usage alone with status 1, and status 111 for other errors. `--help` and
`--version` are Wonderland's additions. A `control/k` that exits with 0 holds
the KILL signal back, as runsv(8) says. The reference sends it anyway. The
command `k` also ends a `./finish` that hangs.

## Host tests

`cargo test -p bu --test services` runs runsv, runsvdir, sv, svok, and svlogd
together: a service with a log service, restarts, the pause between them, the
programs in `control`, and a service that ignores TERM.
