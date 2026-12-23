# runsvdir cases

The daily options are `-P`. The interface is [runsvdir(8)](https://smarden.org/runit/runsvdir.8.html).

The reference is runit 2.2.0-3, the Debian package in the pinned image
(`tools/bcapture/linux.Dockerfile`), run only as a black box.

A runsvdir runs until a signal ends it, so no captured case can show more than
its usage, which bcapture doesn't record. These cases are manual, and the
usage names the `log` operand, which the reference's leaves out.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed. The usage cases are manual, because bcapture records no usage
text, and `golden/ORACLE` says what the reference did for each.

## Exceptions

The diagnostics follow the reference: `runsvdir NAME: LEVEL: WHAT: REASON`,
and the usage alone with status 1. `--help` and `--version` are Wonderland's
additions, and an unknown option is an error here. The reference takes it for
the directory.

## Host tests

`cargo test -p bu --test services` covers new and removed services, names that
start with a dot, and TERM and HUP. `cargo test -p runsvdir` covers the text
that `log` shows.
