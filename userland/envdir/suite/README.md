# envdir cases

It has no options. The interface is [envdir](https://cr.yp.to/daemontools/envdir.html). envdir is
chpst under another name, and shares its code and its host tests.

The reference is daemontools 1:0.76-14, the Debian package in the pinned image
(`tools/bcapture/linux.Dockerfile`), run only as a black box.

The cases cover a value's trailing blanks, an empty file, a NUL, a directory
in the directory (an error here, unlike in chpst), and each error's text.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed.

## Exceptions

The diagnostics follow the reference: `envdir: fatal: WHAT OPERAND: REASON`,
and `envdir: usage: ...`, all with status 111. `--help` and `--version` are
Wonderland's additions.
