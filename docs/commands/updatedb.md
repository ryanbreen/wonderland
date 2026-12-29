<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/updatedb.1. Do not edit it by hand. -->

# updatedb

Write the database of path names that locate reads.

Compared with **GNU Findutils 4.10.0**, the version in Debian 13, in 14 of its [16 test cases](../../userland/updatedb/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
updatedb [OPTION]...
```

Search directories as [find(1)](find.md) does, and write the path of everything in them to a database, sorted by byte. The new database replaces the old one at once, and everyone can read it. So search as a user who sees only what everyone may know, or prune the rest.

A list of paths, types, or options has spaces between its words, so quote it. A path cannot have a space, and a \* in one stands for itself. The search starts in the root directory, where a relative path begins too.

## Options

Each option has its value after an equals sign. The variable that is named with an option holds the value when the option is not given.

- **`--localpaths='path...'`**\
  Search these directories, not /. The variable is `SEARCHPATHS`.

- **`--netpaths='path...'`**\
  Search these directories too, without a look at the types of `--prunefs`. The variable is `NETPATHS`.

- **`--prunepaths='regex...'`**\
  Leave out each directory whose whole path matches one of these regular expressions, with everything in it. Their syntax is that of Emacs, or the one that `-regextype` in `--findoptions` names. None can end with a slash. The default is /afs, /amd, `/proc`, /sfs, `/tmp`, `/usr/tmp`, and `/var/tmp`. The variable is `PRUNEPATHS`.

- **`--prunefs='type...'`**\
  Leave out file systems of these types, as `-fstype` of [find(1)](find.md) names them. The default is 9P, NFS, afs, autofs, cifs, coda, devfs, devpts, ftpfs, fuse.s3fs, iso9660, mfs, ncpfs, nfs, nfs4, proc, shfs, smbfs, and sysfs. The variable is `PRUNEFS`.

- **`--findoptions='option...'`**\
  Give these options, such as `-follow`, to [find(1)](find.md) after the paths. A test needs a `-o` behind it, because the pruning and the printing follow. With `-depth`, [find(1)](find.md) prunes nothing, so what is in the directories of `--prunepaths` is then in the database, as in Debian's. When [find(1)](find.md) refuses an option, such as `-L`, which must stand before the paths, the old database stays and the status is 1. Debian's puts an empty database in its place, and its status is 0. The variable is `FINDOPTIONS`.

- **`--localuser=user`**\
  Search the local directories as this user. Only root can name another user. The variable is `LOCALUSER`. On Breenix, root searches as nobody without this option, unless `--output` names another file, so that [locate(1)](locate.md) shows no names from a folder that only some can read.

- **`--netuser=user`**\
  Search the network directories as this user, by default daemon. Without root's rights the search is the caller's. The variable is `NETUSER`.

- **`--output=file`**\
  Replace this file, not `/var/cache/locate/locatedb`.

- **`--dbformat=format`**\
  Write LOCATE02, the default, or slocate. The [locate(1)](locate.md) of this collection reads the first only.

- **`--help`**\
  Show a summary of the options.

- **`--version`**\
  Show the version.

## Exit status

0 when the database was written, even if parts of the search failed, 1 when a word is wrong or the search cannot start, and 2 when the file cannot be written.

## Notes

When the search cannot start, for example because the user is unknown or an option of [find(1)](find.md) is wrong, the old database stays. Debian's updatedb writes an empty one over it and exits with 0.

With a `-regextype` whose groups have no backslashes, such as posix-extended, Debian's updatedb leaves out none of the `--prunepaths`. This one leaves them out.

Debian's updatedb takes a \* in a list as a pattern for file names, starts [su(1)](su.md) for the user of `--localuser`, which asks others than root for a password, and adds what a command of `-exec` prints to the database. This one prints that to standard output.

## Where it works

FreeBSD and macOS have no `/var/cache/locate` at first, and updatedb makes it, with the mode 0755. FreeBSD's own database, `/var/db/locate.database`, is of another form, and locate here does not read it. updatedb looks for the files itself, and starts no [find(1)](find.md).

On FreeBSD the database of root has only what the user nobody can see, as FreeBSD's own has. A child process of updatedb takes on the user ID and the groups of nobody for good, searches, and hands the names to its parent, which writes the database. This is the default of both `--localuser` and `--netuser` there when root runs updatedb. If root names another user, only root can read the database.

On Linux, as with Debian's updatedb, on macOS, and on Breenix with `--output`, root searches as root when `--localuser` names nobody else, and everyone can read the database. So it shows the names in directories that are closed to others. Write `--localuser=nobody` to leave those out.

## Related

[find(1)](find.md), [locate(1)](locate.md)

[Manual page](../../userland/man/pages/man1/updatedb.1) · [All commands](README.md)
