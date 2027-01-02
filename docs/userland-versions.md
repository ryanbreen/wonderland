# Userland command versions

Each command in `userland/` has its own version. `COMMAND --version` prints the
version in that command's `Cargo.toml`, with this first line in all but two:

```text
NAME (Wonderland) VERSION
```

NAME is the name the command was run as, such as `egrep`, `mkfs.ext2`, or `[`.
The line comes from `bu_diag::version_line`. A command whose reference prints
more lines, such as a license or a feature list, prints them after this one.
`bzip2`, `bunzip2`, `bzcat`, `debugfs`, and `dumpe2fs` write it to standard error.
The others write it to standard output.

A command that stands for a program of GNU Coreutils, Binutils, Findutils, Diffutils, grep,
sed, awk, tar, cpio, m4, patch, or wget prints a second line, and `make` has one of its own:

```text
strip (Wonderland) 0.1.1
It works like GNU strip (GNU Binutils) 2.44, and is no part of GNU.
```

Configure scripts ask for it. They look for the name of the GNU program, and some for its
version behind the name. Without it, those of libtool do not strip libraries, and `make` and
`install` go through a slower shell script to make folders. The names and versions are in
`userland/crates/bu-bytes`, and a test there compares them with
[what each command was compared with](compatibility.md).

Where a command's manual gives `-V` the same meaning, `-V` prints the same line:
for example `ip`, `netstat`, `route`, `ss`, `setfont`, `ps`, `chsh`, `chfn`,
`fatlabel`, and `dumpe2fs`.
`clear -V`, `reset -V`, and `resize -v` are their references' version options;
`--version` works for them as well. The version goes up only when the command
changes, so it tells you whether a host runs the bytes you expect.

## The commands that do not print their own version

`jq --version` prints `jq-1.7`, as Debian's does, because scripts take the number
out of that line. The last line of `jq --help` is `jq (Wonderland) VERSION`.

`test` returns 0 without output for `--version`. The word is an operand, and a
lone nonempty string is true. `[ --version` prints the version of `bracket`,
which is its own package. To find the version of an installed `test`, read the
manifest at the commit it was built from:

```sh
git show COMMIT:userland/test/Cargo.toml
```

The release page's artifact list has the SHA-256 of each core command.

## Check the versions

`python3 tools/breplay/versions.py BINARIES [PROGRAM]...` runs `NAME --version` for each
command, from a folder that `scripts/install.sh` made, and compares the first line with
the command's manifest. A command that is not there is an error, and
[breplay's guide](../tools/breplay/README.md#every-suite) says how to give it all of them.

## Raise the versions

`scripts/bump-versions.py [BASE] [TARGET]` compares two commits. `BASE` is the
commit that a host last installed, and `TARGET` is `HEAD` by default. It raises
the patch version by one for each command with a changed file in one of these:

- its own package, including its tests and suite
- a package it is built from, at any depth, for any target

Development dependencies do not count, because they are not in the program.
The `bu-*` crates and libbreenix keep their versions.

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

Both start out as this repository's first commit. The next run starts at `target`.
These runs leave the versions as they are:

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
