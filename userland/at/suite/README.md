# at cases

The reference is Debian 13's at in the pinned image (`tools/bcapture/linux.Dockerfile`). It has one
folder of jobs, which the system keeps, so the cases of at, atq, atrm, batch, and atd give a folder of
their own with `--spool` and are marked `manual`. The reference ran the same commands over the same files in its
own folder, and `golden/ORACLE` says for each case what it did.

`userland/crates/bu-at/src/times.tsv` has 529 forms of time with the reference's answers, and
`cargo test -p bu-at` compares each of them.

## Exceptions

Messages such as `Garbled time` and `Cannot find jobid 9` carry no program name, as the reference's do.

atd differs from the reference on purpose: it never runs a job a second time that had started, and with `-s` it starts
at most one batch job, as the daemon does.

## Tests of a whole system

These change the system that they run on, so they ask for a container or a virtual machine of its own.

- `userland/atd/tests/rights.sh` has three accounts and a real atd. It checks what one user can do to another.
- `userland/atd/tests/steps.sh` ends atd and each program that it starts at every system call, from a job that is
  due to its mail, and lets calls fail. It needs strace(1). No job may be lost, and none may run twice.
