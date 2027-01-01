The reference is e2fsprogs 1.47.2's lsattr in the pinned Debian image, on
the capture container's tmpfs. The cases list files that carry no flags, so
the columns are dashes everywhere; the flag letters and long names are
covered by host tests of the formatter (`cargo test -p lsattr`). Setting a
flag first needs CAP_LINUX_IMMUTABLE or a filesystem the container lacks.

An unknown option prints this command's own usage line, which bcapture
refuses to record, so a host test checks it instead. macOS and FreeBSD
have no project number, so `project` is declared unsupported there.

Where files have a version number, as on ext4 and on BreenFS, it differs
each time, so `-v` has a host test in `tests/command.rs`.
