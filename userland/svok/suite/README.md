# svok cases

It has no options. The interface is [svok](https://cr.yp.to/daemontools/svok.html).

The reference is daemontools 1:0.76-14, the Debian package in the pinned image
(`tools/bcapture/linux.Dockerfile`), run only as a black box.

The cases ask about directories that nothing supervises: status 100 and no
output.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed.

## Exceptions

A wrong use has status 100 too, as in the reference. `--help` and `--version`
are Wonderland's additions.

## Host tests

`cargo test -p bu --test services` asks about a service that runs.
