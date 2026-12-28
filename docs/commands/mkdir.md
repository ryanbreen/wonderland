<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/mkdir.1. Do not edit it by hand. -->

# mkdir

Create directories and missing parents.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 17 of its [18 test cases](../../userland/mkdir/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Make a directory and those above it. The permissions are for the last one.

```sh
mkdir -p -m 750 work/in
```

## Usage

```
mkdir [OPTION]... DIRECTORY...
```

Each operand names a new directory. An existing name normally causes an error.

## Options

- **`-p`**, **`--parents`**\
  Create missing ancestors and accept existing directories. A file blocking the path still fails. Where a directory has a default access control list, that list decides the permissions of what is made in it, and the umask does not count.

- **`-m`**, **`--mode=MODE`**\
  Set permissions on the final directory using octal or symbolic notation. Symbolic notation starts from `a=rwx`, and the umask counts only for an operation that names nobody, such as `-w`. A set-group-ID bit from the parent stays unless MODE names it. As in the reference, naming s, or t alone, can leave the group and the others without the write permission that MODE does not name: +t gives 1755.

- **`-v`**, **`--verbose`**\
  Print each directory created.

## Limits

A path longer than the system takes in one call, which is 4,096 bytes on Linux, is an error, with `-p` too.

On FreeBSD and macOS a new directory always takes the group of its parent, and so does everything made in it. A set-group-ID bit of the parent has no meaning there, and the new directory does not get it.

Wonderland sets no security labels. `-Z` has no effect and `--context=LABEL` gives a warning.

## Related

[rmdir(1)](rmdir.md), [chmod(1)](chmod.md)

[Manual page](../../userland/man/pages/man1/mkdir.1) · [All commands](README.md)
