# sysctl cases

The cases that change a setting need root and a Breenix machine that nobody else
is using, with `BTEST_ALLOW_ROOT=sysctl`. Check that
`/proc/sys/kernel/domainname` matches the boot default on the last line
of [the input file](inputs/config.in). The command and stdin cases write a
temporary value and restore that default within the same invocation. Check the
file again at the end, also after a failed run.

The Linux reference container cannot change UTS fields. The four manual
cases check those writes and Breenix's own help. The other cases use
`bcapture --linux`. The system case restricts writes to a nonexistent key.
The host test uses a private tree to check actual configuration precedence.

The daily options are `-a -w -p -n`. Full coverage adds
`-e -N -q -b -r -A -d -f -X -o -x --system`. The two compatibility options that
do nothing, `-o` and `-x`, count together.
