# sa cases

The daily options are `-a -c -m -u -n -r -s -i -l`. Full coverage adds the
other sorts and columns, `-v -f`, `--group-summary`, `--separate-forks`,
`--ahz`, the `--other-*-file` options, and `-h -V`.
See [sa(8)](https://man7.org/linux/man-pages/man8/sa.8.html) and
[acct(5)](https://man7.org/linux/man-pages/man5/acct.5.html).

The cases read the `acct` fixture and its summary files. The `-s` cases
compare the user summary file the merge writes, byte for byte. The
reference leaves seven padding bytes of each command summary row
uninitialized, so the suite does not compare that file; a host test checks
its merged counts and doubles bit for bit against the reference's. `junk-yes` and `junk-no` answer the `-v`
prompts from standard input.

Five cases are written by hand: `extra`, `bad-ahz`, `bad-threshold`,
`merge-users`, and `print-users-users`. The reference prints these fatal
errors to standard output, prefixed with its full path, which bcapture
does not normalize; the goldens keep the wording and status, with the
message on standard error as `sa: ...`. `--debug` prints the reference's
internal state and is not implemented. Host tests cover merging into the
summary rows, the prompt order, the cpu-storage integral, and the report
conflicts.
