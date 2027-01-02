<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lsattr.1. Do not edit it by hand. -->

# lsattr

List files' inode flags.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in all of its [11 test cases](../../userland/lsattr/suite).

[Where it works](#where-it-works) says how the systems differ.

## Examples

Show the flags of the files here.

```sh
lsattr
```

## Usage

```
lsattr [-RVadlpv] [FILE ...]
```

Print each FILE's inode flags, one line per file: a column of letters, a dash for each flag that is clear, then the name. A directory operand lists the files in it unless `-d` is given. Without operands, list the current directory. The letters are those [chattr(1)](chattr.md) sets.

Links, pipes, sockets, and devices have no flags. lsattr names each one on standard error. That is a failure only for an operand.

## Options

- **`-R`**\
  List the contents of directories recursively.

- **`-V`**\
  Print the version on standard error before listing.

- **`-a`**\
  Include entries whose names start with a dot.

- **`-d`**\
  List a directory operand itself, not its contents.

- **`-l`**\
  Print the flags' long names, separated by commas.

- **`-p`**\
  Print each file's project number first.

- **`-v`**\
  Print each file's version (generation) number first.

## Exit status

0 when every file was listed, 1 when any could not be.

## Where it works

On macOS and FreeBSD the flags come from the file's `st_flags`, which keep three of them: no dump (d), immutable (i), and append only (a). There is no project number, so `-p` fails.

Breenix keeps i, a, d, A, S, and, for a directory, D. Its project number is always 0.

## Related

[chattr(1)](chattr.md), ioctl\_iflags(2)

[Manual page](../../userland/man/pages/man1/lsattr.1) · [All commands](README.md)
