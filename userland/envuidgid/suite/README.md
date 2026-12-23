# envuidgid cases

It has no options. The interface is [envuidgid](https://cr.yp.to/daemontools/envuidgid.html).
envuidgid is chpst under another name, and shares its code.

The reference is daemontools 1:0.76-14, the Debian package in the pinned image
(`tools/bcapture/linux.Dockerfile`), run only as a black box.

The cases name the account `root`, whose numbers every system agrees on.
breplay lets this suite read the account files.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed.

## Exceptions

The diagnostics follow the reference: `envuidgid: fatal: unknown account
NAME` with status 111, and `envuidgid: usage: ...` with status 100. `--help`
and `--version` are Wonderland's additions.
