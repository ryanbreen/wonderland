# softlimit cases

The daily options are `-o -m -f -t -c`. The interface is [softlimit](https://cr.yp.to/daemontools/softlimit.html).
softlimit is chpst under another name, and shares its code.

The reference is daemontools 1:0.76-14, the Debian package in the pinned image
(`tools/bcapture/linux.Dockerfile`), run only as a black box.

The cases read limits back with the shell's `ulimit` where every shell shows
the same unit. macOS refuses a limit on all memory, so `hosts.tsv` declares
`memory` unsupported there.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed.

## Exceptions

The diagnostics follow the reference: `softlimit: usage: ...` with status 100,
and `softlimit: fatal: WHAT OPERAND: REASON` with status 111. `--help` and
`--version` are Wonderland's additions.
