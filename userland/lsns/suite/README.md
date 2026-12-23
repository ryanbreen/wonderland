# lsns cases

The daily options are `-t -o -n -r -J`. Full coverage adds `-l -P -p -Q -u -W -T -H
-h -V` and `--output-all`. See [lsns(8)](https://man7.org/linux/man-pages/man8/lsns.8.html) and
[namespaces(7)](https://man7.org/linux/man-pages/man7/namespaces.7.html).

The reference is util-linux 2.41.5's lsns in the pinned Debian image. Most of what
lsns prints differs from run to run. The first user namespace has a fixed inode
number, so the cases print it alone, or only the types. breplay lets the suite read
`/proc`. macOS and FreeBSD have no namespaces, so `hosts.tsv` declares the cases
that list them unsupported there.

The host tests (`cargo test -p lsns`) cover the trees by owner and by
parent, persistent namespaces and their mounts, network namespace IDs, each
column, the processes of one namespace, and the filter, on a made-up process
table whose expected text the reference printed for the same arrangement.

## Exceptions

- No column is cut to the width of a terminal, so `-u` changes nothing.
- `-Q` also works with a NAMESPACE operand.
- A process whose namespaces cannot be read is skipped, and a kernel without
  `/proc/self/ns` is an error with status 1.
- A bad filter prints `failed to parse "EXPR": invalid filter expression`.
- `-o ,TYPE` names the whole list as the unknown column.
- With `-J`, the mounts of NSFS are one string with commas between them.
