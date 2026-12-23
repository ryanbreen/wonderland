# dump-utmp cases

The daily options are `-r -R -n`. Full coverage adds `-h --version`. See
[dump-utmp(8)](https://manpages.debian.org/trixie/acct/dump-utmp.8.en.html).

The reference is GNU acct 6.6.4's dump-utmp in the pinned Debian image. The
fixture's files are login records in utmp(5)'s 400-byte form, which dump-utmp
tells from the 384-byte form by the file. `fields` has every record type, the
longest names, IDs that do not print, and times and types out of the usual
range. Every case is unprivileged.

dump-utmp differs from the reference in these places, which the host tests
(`cargo test -p dump-utmp`) cover:

- `-r` with a partial record at the end of the file prints the whole records.
  The reference ends on a signal.
- `-h` succeeds. The reference prints its usage with status 1.
- `--version` is added.
