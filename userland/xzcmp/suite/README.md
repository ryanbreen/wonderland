# xzcmp cases

The daily options are `-s -n -i -l`. See
[xzcmp(1)](https://manpages.debian.org/trixie/xz-utils/xzcmp.1.en.html).

The reference is XZ Utils 5.8.1 in the pinned Debian image. The cases run our
cmp.

On FreeBSD without fdescfs(4), a descriptor above 2 has no name, so cmp reads one of
two expanded files from a named pipe, and its messages hold that pipe's path. The
files under `hosts/freebsd` are the reference's with `{pipe:5}` in place of
`/dev/fd/5`. It accepts that path, and `/dev/fd/5` where fdescfs is mounted.

In `damaged`, xz's message about the file comes before cmp's about the end of the
data, because the pipe stays open until the first is written.

The reference's message for a missing file holds a line number of its shell.
This command writes `cannot open FILE: REASON`, which the host tests (`cargo
test -p xzdiff`) cover. They also cover detached option values, options after
operands, and compressed data under a plain name, none of which the reference
takes.

When cmp stops at the first difference, the reference does not notice damage
after it. This command checks both files to their end, reports the damage, and
returns 2, which `cargo test -p xzcmp` covers.
