# mandb cases

The daily options are `-c -f -p -q -s -t`. Full coverage adds `-u -C -d --help --usage
--version` and the long names. See [mandb(8)](https://manpages.debian.org/trixie/man-db/mandb.8.en.html).

The reference is man-db 2.13.1's mandb. As root it gives its files to the user
man, which the capture container does not allow, so bcapture runs it as user
65534, and every case has `-u` so that the answer does not depend on who runs
it. The hierarchy's absolute path is replaced by the case's own.

The index is this project's own format (mandb(8) in `userland/man/pages`), so the
cases compare what mandb says, and the host tests what it writes. A fixture
has one section, because the reference reads directories in the file system's
order and ours in the order of their names.

These differ on purpose, and no case records them:

- a changed page's old names are removed, where the reference keeps them;
- a stray formatted page counts once, where the reference counts its names;
- `-f` takes a relative name, where the reference finds no such page;
- a page that only includes another adds its own name, and no other;
- a formatted page is indexed even when the reference cannot parse its NAME;
- there is no warning about MANPATH when the hierarchies are given.

The host tests (`cargo test -p mandb`) cover the index's format, updates,
removals and `-p`, `-f`, stray pages, several sections and languages, `-t`
writing nothing, and the help and version output.
