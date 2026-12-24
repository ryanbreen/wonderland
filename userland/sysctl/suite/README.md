# sysctl cases

The cases that write are privileged. Run them only on the dedicated development VM, under
the deployment lock, with `BTEST_ALLOW_ROOT=sysctl`. Check that
`/proc/sys/kernel/domainname` matches the boot default on the last line
of [the input file](inputs/config.in). The command and stdin cases write a temporary value and restore
that default within the same invocation. Verify the file again before
releasing the lock, including on a failed run.

The Linux reference container cannot change UTS fields. Three manual cases
check those writes, and a fourth our own help. The system case restricts
writes to a key that doesn't exist, which the original has no option for.
The other cases use `bcapture --linux`, and need no privilege.
The host test uses a private tree to check actual configuration precedence.

The daily options are `-a -w -p -n`. Full coverage adds
`-e -N -q -b -r -A -d -f -X -o -x --system`. The plan lists 16 spellings
for 15 options. Count the two compatibility no-ops together.
