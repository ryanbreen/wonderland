# chpst cases

The daily options are `-e -u -U -n -l -C -o`. The interface is [chpst(8)](https://smarden.org/runit/chpst.8.html).

The reference is runit 2.2.0-3, the Debian package in the pinned image
(`tools/bcapture/linux.Dockerfile`), run only as a black box.

The cases cover the environment directory (a value's trailing blanks, an
empty file, a NUL, an empty line, and a directory in it), the numbers that
`-U` sets, `-n`, `-C`, both locks, `-o` and the other limits, and each error's
text and status. `user-refused` asks for user 0, which the kernel refuses an
ordinary account. breplay runs the `nice` case at its own priority.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed. The usage cases are manual, because bcapture records no usage
text, and `golden/ORACLE` says what the reference did for each.

## Exceptions

chpst's diagnostics follow the reference: `chpst: fatal: WHAT: OPERAND:
REASON` with status 111, and the usage alone with status 100. `--help` and
`--version` are Wonderland's additions. A user of `:5:`, with an empty group,
is an error here. The reference runs the program with group 0.

## Host tests

`cargo test -p chpst` covers `-b`, `-0`, a program that holds the lock while
`-L` fails and `-l` waits, and a refused change of user that runs nothing.
