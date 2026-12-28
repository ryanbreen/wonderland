<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/run-parts.8. Do not edit it by hand. -->

# run-parts

Run executable files from a directory.

Compared with **debianutils 5.23.2**, the version in Debian 13, in all of its [15 test cases](../../userland/run-parts/suite).

## Usage

```
run-parts [OPTIONS] DIRECTORY ...
```

Run files in byte order. Names may contain ASCII letters, digits, underscores, and hyphens. `--regex` ERE replaces the name rule. `--reverse` reverses the order. With several directories, a name stands for what the first of them that has it holds, so a file without the execute permission there hides the ones after it.

`--lsbsysinit` takes the names of the Linux Standard Base instead: lowercase letters, digits, underscores, and hyphens after a first letter or digit, as in `x_y`, or parts with dots and a hyphen before the last one, as in org.example-job. Names that end in `.dpkg-old`, `.dpkg-dist`, `.dpkg-new`, or `.dpkg-tmp` are left out. The original runs such a file when its name starts with a dot or an underscore. The last of `--regex` and `--lsbsysinit` holds.

`--test` lists executable matches without running them. `--list` includes non-executable matches. `--report` writes the name of a script ahead of its first output, on the same stream. When both streams have output at that moment, the name goes to standard output. A script goes on when its output cannot be written, as on a full disk. That is then an error with the status 1, unless the script itself failed. `-v` announces each launch with its arguments. The exit status is that of the last file that failed. It is 1 for one that a signal ended or that could not be run.

Repeat `-a` ARG to pass arguments. `-u` MASK sets the octal umask. `--new-session` creates a session per process. `--exit-on-error` stops at the first failure.

`--stdin` gives each file all of standard input, which is kept in a temporary file meanwhile. Without it, the first file that reads it takes it. `--debug` explains on standard error which names are taken and which files are looked at.

[Manual page](../../userland/man/pages/man8/run-parts.8) · [All commands](README.md)
