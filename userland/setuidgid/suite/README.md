# setuidgid cases

It has no options. The interface is [setuidgid](https://cr.yp.to/daemontools/setuidgid.html).
setuidgid is chpst under another name, and shares its code.

The reference is daemontools 1:0.76-14, the Debian package in the pinned image
(`tools/bcapture/linux.Dockerfile`), run only as a black box.

`refused` asks for the account `root`, which the kernel refuses an ordinary
account, so the program doesn't run. breplay lets this suite read the account
files.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed.

## Exceptions

The diagnostics follow the reference: `setuidgid: fatal: WHAT: REASON` with
status 111, and `setuidgid: usage: ...` with status 100. `--help` and
`--version` are Wonderland's additions.

## Host tests

`cargo test -p chpst` checks that a refused change of user runs nothing.
