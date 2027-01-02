<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ln.1. Do not edit it by hand. -->

# ln

Make hard links or symbolic links.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [35 test cases](../../userland/ln/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Make a symbolic link with a relative path.

```sh
ln -sr data/latest current
```

## Usage

```
ln [OPTION]... TARGET... [DEST]
```

A hard link gives the same file another name. With a directory destination each link takes the last component of its target.

## Options

- **`-s`**, **`-r`**\
  Store a target path in a symbolic link. With `-sr` compute the path relative to the new link's directory.

- **`-L`**, **`-P`**\
  Hard link the referent or the symbolic link itself. Directory hard links are refused unless `-d` or `-F` requests an attempt.

- **`-f`**, **`-i`**, **`-n`**\
  Replace an entry, ask first or treat a destination link to a directory as a link to replace. [rm(1)](rm.md) says which answers are a yes. The last of `-f` and `-i` counts. With `-f`, a hard link that the same command just made is not replaced, unless numbered backups save it.

- **`-t DIR`**, **`-T`**\
  Use DIR as the destination directory or treat DEST as the exact output name.

- **`-b`**, **`--backup[=CONTROL]`**, **`-S TEXT`**\
  Save replaced entries. Choose simple or numbered backups. A `-b` or `--backup` without CONTROL keeps the kind that an earlier one chose. Set the simple suffix with `-S`.

- **`-v`**, **`--verbose`**\
  Report each completed operation.

## Limits

A symbolic link that would replace itself, as with ln `-sf` l . where l is one, is refused. The original replaces it with a link to its own name, and what it led to is lost.

An unknown CONTROL is an error before any link is made. The original makes the link first where DEST does not exist, and then fails.

With `-b`, a second source of the same name is refused where its backup would replace that of the old file. The original moves the new link of the first source over it. Numbered backups keep all of them. Where the file system takes two names for one, such as Case and case, the second source is refused too, as in [cp(1)](cp.md).

A symbolic link counts TARGET from its own directory, and ln does not look whether it leads anywhere: ln `-sf` x out/x replaces out/x with a link to itself, as in the original. With `-r` the link leads to x, and with `-b` the old file stays.

A backup never takes the place of the file that the new link leads to, or of a link on the way there: ln `-s` `-b` f\~ f is refused, and both files stay.

Numbered backups that several programs make of one name at the same moment get a number each. When another program puts a file at the destination while ln makes a simple backup, ln fails, and leaves that file and the backup. FreeBSD and some file systems, such as NFS, cannot rename a file only where the new name is free. There ln looks once more just before it renames, and replaces a file that comes after that look.

## Related

[link(1)](link.md), [readlink(1)](readlink.md)

[Manual page](../../userland/man/pages/man1/ln.1) · [All commands](README.md)
