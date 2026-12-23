# sv cases

The daily options are `-v -w`. The interface is [sv(8)](https://smarden.org/runit/sv.8.html).

The reference is runit 2.2.0-3, the Debian package in the pinned image
(`tools/bcapture/linux.Dockerfile`), run only as a black box.

The cases ask about directories that no runsv supervises, so every answer is
the same each time: each command's report and status, several services at
once, `SVDIR`, `-v`, and `-w`.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed. The usage cases are manual, because bcapture records no usage
text, and `golden/ORACLE` says what the reference did for each.

## Exceptions

As in the reference, reports go to standard output without the command's name
(`ok: `, `fail: `, `warning: `), the usage goes to standard error with status
100, and the status is the number of services with trouble. `--help` and
`--version` are Wonderland's additions.

## Host tests

`cargo test -p bu --test services` runs sv against live services: every state
that `status` shows, waiting, `./check`, the time running out, and the
`force-` commands.
