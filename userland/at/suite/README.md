# at cases

The reference is Debian 13's at in the pinned image (`tools/bcapture/linux.Dockerfile`). It has one
folder of jobs, which the system keeps, so the cases of at, atq, atrm, batch, and atd give a folder of
their own with `--spool` and are marked `manual`. The reference ran the same commands over the same files in its
own folder, and `golden/ORACLE` says for each case what it did.

`userland/crates/bu-at/src/times.tsv` has 525 forms of time with the reference's answers, and
`cargo test -p bu-at` compares each of them.

## Exceptions

Messages such as `Garbled time` and `Cannot find jobid 9` carry no program name, as the reference's do.

A test of the rights, with three accounts and a real atd, is in `userland/atd/tests/rights.sh`. It changes
the system that it runs on, so it asks for a container or a virtual machine of its own.
