# Userland command versions

Each command in `userland/` has its own version. `COMMAND --version` prints the
version in that command's `Cargo.toml`, with this first line:

```text
NAME (Wonderland) VERSION
```

NAME is the name the command was run as, such as `egrep`, `mkfs.ext2`, or `[`.
The line comes from `bu_diag::version_line`. A command whose reference prints
more lines, such as a license or a feature list, prints them after this one.
`bzip2`, `bunzip2`, `bzcat`, `debugfs`, and `dumpe2fs` write it to standard error.
The others write it to standard output.

Where a command's manual gives `-V` the same meaning, `-V` prints the same line:
for example `ip`, `netstat`, `route`, `ss`, `setfont`, `ps`, `chsh`, `chfn`,
`fatlabel`, and `dumpe2fs`.
`clear -V`, `reset -V`, and `resize -v` are their references' version options;
`--version` works for them as well. The version goes up only when the command
changes, so it tells you whether a host runs the bytes you expect.

`bu` is the exception. `bu --version` prints the release, from
`userland/CORE-RELEASE`, and `bu COMMAND --version` prints the command's version.
The two numbers do not follow each other: release 0.1.0 can hold a command at 0.1.5.

## The command that does not print a version

`test` returns 0 without output for `--version`. The word is an operand, and a
lone nonempty string is true. `[ --version` prints the version of `bracket`,
which is its own package. To find the version of an installed `test`, read the
manifest at the commit it was built from:

```sh
git show COMMIT:userland/test/Cargo.toml
```

The release page's artifact list has the SHA-256 of `bu` and of each core command.

## The version table

`crates/bu-versions` runs `NAME --version` for the installed Wonderland names
in its table and compares the first line with the name's manifest. Breenix's own
programs (the members of `userland/Cargo.breenix.toml`) are left out of its table
and its dependencies, so Wonderland's workspace resolves without them. Run
`python3 crates/bu-versions/generate.py` in `userland/` after adding, removing, or
renaming a command.

## Raise the versions

`scripts/bump-versions.py [BASE] [TARGET]` compares two commits. `BASE` is the
commit that a host last installed, and `TARGET` is `HEAD` by default. It raises
the patch version by one for each command with a changed file in one of these:

- its own package, including its tests and suite
- a package it is built from, at any depth, for any target
- a file that `EMBEDDED` in the tool lists for either of those, such as the two
  `setfont` fonts inside `btest`

Development dependencies do not count, because they are not in the program.
`bu` counts as a command. The other `bu-*` crates and libbreenix keep their
versions.

A changed row in `[workspace.dependencies]` of `userland/Cargo.toml` counts as a
change to each package that inherits it. Other changes to that file, such as a
build profile, belong to no package, so they do not raise a version.

For a host that last installed COMMIT, run `scripts/bump-versions.py COMMIT`,
then `git add -u userland` and `git add userland/VERSIONS-BASE`, and commit with a
message such as `Raise the versions of changed userland commands`.

Run it just before an install, as one commit, so that changes made side by side
leave the version lines alone.

The output has one tab-separated row per command: the package, the old version,
the new version, and the changed paths. The tool also updates
`userland/Cargo.lock` offline and writes `userland/VERSIONS-BASE`. It does not
commit.

The tool works offline. It stops before it edits a file if a partial clone lacks
a blob it must read, or if rustup lacks the pinned toolchain.

## Repeat runs

`userland/VERSIONS-BASE` holds the two commits of the last run, one per line:

- `base COMMIT`, the commit the comparison started from
- `target COMMIT`, the commit the versions now cover

The next run starts at `target`. These runs leave the versions as they are:

- the same `BASE` and `TARGET` again
- a run after the commit that raised the versions, with no other change
- a run for a second host whose last install is older than `target`, with no
  other change

Only a command version that went up by one patch counts as an earlier run's
edit. Any other version change, such as a new version for a `bu-*` crate, is a
change to that package.

Omit `BASE` after the first run. If you give a `BASE` that is newer than
`target`, the tool uses it and prints a note, because the commands that changed
between the two keep their versions.

## Versions in code and in suites

`CARGO_PKG_VERSION` names the crate that is being compiled. A command passes its
own to any shared code that prints it. `b2sum`'s `main`, for example, calls
`cksum::run_with_args("b2sum", env!("CARGO_PKG_VERSION"), argv)`.

A suite golden writes `{version:NAME}` where the command prints its version.
The runners replace it with the version in `userland/NAME/Cargo.toml`.
