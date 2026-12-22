The reference is util-linux 2.41.5's fstrim in the pinned Debian image.
The capture container's tmpfs refuses FITRIM, so the single-directory cases
record that refusal, the dry run, and the option errors. `-a` and `-A`
read the host's own mount table and fstab, which differ from host to host,
so no case runs them. The `listed-*` cases exercise the same selection
with `-I` and fixture tables: a missing table, an empty one, a device that
is not mounted, and a memory filesystem. Host tests cover the table parser,
`-t`, and the rules that pass entries over (`cargo test -p fstrim`).

`listed-empty` and `listed-missing-empty` are manual: the reference exits
255 there, which bcapture reads as a failure of the container. Breenix
serves FITRIM to root and answers EOPNOTSUPP until a filesystem trims
(need K38).
