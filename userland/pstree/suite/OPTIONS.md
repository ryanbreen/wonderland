# pstree(1) coverage

The suite runs `-p -a -u -h -s -Z` beside a process that btest starts, and the messages for
an unknown user, a process that is not there, and `-H` without a terminal. `No such user
name:`, `Process N not found.`, `No processes found.`, `TERM is not set`, and `procfs file
for TYPE namespace not available` do not start with `pstree:`, as in the reference.

Everything else needs a machine whose processes are known. `src/tests.rs` makes the files of
one up, and holds what the reference printed with those files mounted over /proc: threads
with `-t` and `-T`, namespaces with `-S` and `-N`, labels with `-Z`, `-C age`, `-G`, and
lines that are cut.
