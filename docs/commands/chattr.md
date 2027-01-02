<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/chattr.1. Do not edit it by hand. -->

# chattr

Change files' inode flags.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in all of its [15 test cases](../../userland/chattr/suite).

[Where it works](#where-it-works) says how the systems differ.

## Examples

Protect a file from every change, also by root.

```sh
chattr +i settings.conf
```

Allow changes again.

```sh
chattr -i settings.conf
```

## Usage

```
chattr [-RVf] [-v VERSION] [-p PROJECT] [+-=FLAGS] ... FILE ...
```

Change the inode flags of each FILE. +FLAGS sets the flags named, `-FLAGS` clears them, and =FLAGS makes them the only ones set. = may not be combined with + or `-`. At least one mode or `-v` or `-p` is required.

The letters: a (append only), A (no access time updates), c (compressed), C (no copy on write), d (no dump), D (synchronous directory updates), e (extents), F (case-insensitive directory), i (immutable), j (data journaling), m (no compression), P (project hierarchy), s (secure deletion), S (synchronous updates), t (no tail merging), T (top of a directory hierarchy), u (undeletable), and x (direct access). The filesystem decides which it keeps; setting i or a needs privilege.

Links, pipes, sockets, and devices have no flags. chattr names each one, also below a directory with `-R`, and its exit status is then 1.

## Options

- **`-R`**\
  Change directories and their contents recursively.

- **`-V`**\
  Print the version, and each file's new flags.

- **`-f`**\
  Leave out most error messages.

- **`-v VERSION`**\
  Set the version (generation) number.

- **`-p PROJECT`**\
  Set the project number.

## Exit status

0 when every file was changed, 1 when any could not be.

## Where it works

On macOS and FreeBSD only d, i, and a map to `st_flags` (chflags(2)); other letters are refused as unsupported, whether added, removed, or set with =, and there is no version or project number.

Breenix keeps i, a, d, A, S, and, for a directory, D, and its kernel refuses the other letters as unsupported. i and a need root. Nobody can set a version number there, as on Linux with an ext4 that has checksums, and the only project number is 0.

## Related

[lsattr(1)](lsattr.md), ioctl\_iflags(2)

[Manual page](../../userland/man/pages/man1/chattr.1) · [All commands](README.md)
