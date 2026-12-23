# svlogd cases

The daily options are `-r -R -l -b`. The interface is [svlogd(8)](https://smarden.org/runit/svlogd.8.html).

The reference is runit 2.2.0-3, the Debian package in the pinned image
(`tools/bcapture/linux.Dockerfile`), run only as a black box.

The cases record the file `current` that svlogd leaves: added lines, two
directories, characters that don't print, `-r` and `-R`, patterns, a prefix,
and a long line with a small buffer. No case adds a time or rotates a log,
because both would hold the clock.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed. The usage cases are manual, because bcapture records no usage
text, and `golden/ORACLE` says what the reference did for each.

## Exceptions

The diagnostics follow the reference: `svlogd: LEVEL: WHAT: OPERAND: REASON`,
the usage alone, and status 111 for both. `--help` and `--version` are
Wonderland's additions. A `-b` that isn't a number is an error here, and the
reference reads it as 0. When the input ends without a newline, svlogd keeps
the last line and ends it. The reference loses it.

## Host tests

`cargo test -p svlogd` covers the configuration, the patterns, and the times.
`cargo test -p bu --test services` covers rotation, the processor and its
state, HUP, ALRM, and TERM, and an unfinished last line.
