<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/chacl.1. Do not edit it by hand. -->

# chacl

Change or list the access control lists of files.

Compared with **acl 2.3.2**, the version in Debian 13, in all of its [24 test cases](../../userland/chacl/suite).

## Examples

Set what the owner, the group, and others may do.

```sh
chacl u::rwx,g::r-x,o::r-- file
```

Let the user bob read the file too.

```sh
chacl u::rwx,g::r-x,o::r--,u:bob:r--,m::r-x file
```

List the entries of a directory.

```sh
chacl -l dir
```

## Usage

```
chacl acl pathname ...
chacl -b acl dacl pathname ...
chacl -d dacl pathname ...
chacl -R|-D|-B|-l pathname ...
chacl -r acl pathname ...
```

chacl, the IRIX command, sets each *pathname*'s access ACL to *acl*, and its default ACL to *dacl*. An ACL is comma-separated `tag:name:perms` entries, where *tag* is `user` (`u`), `group` (`g`), `mask` (`m`), or `other` (`o`), an empty *name* means the owner or owning group, and *perms* are r, w, and x, or dashes. Blanks may surround the entries. An ACL with a named user or group needs a mask; chacl refuses an ACL that is not valid and names the entry, counted from 0, where the check failed.

chacl writes the whole ACL attribute, so a filesystem or host that keeps no ACL refuses every change and every listing.

## Options

- **`-b`**\
  Set the access ACL and the default ACL.

- **`-d`**\
  Set the default ACL only.

- **`-R`**\
  Remove the access ACL.

- **`-D`**\
  Remove the default ACL.

- **`-B`**\
  Remove both ACLs.

- **`-l`**\
  List each file's name and its ACLs in the short text form, as *name* `[access]` or, for a directory with a default ACL, *name* `[access/default]`.

- **`-r`**\
  Set the ACLs of each directory's files too, the files first. A symbolic link named on the command line is followed; one found below it is passed over, neither entered nor changed. Each file below it is looked up in the directory the walk opened and opened without following a link, and its ACLs are written to the file opened, so a link put in the place of a directory during the walk does not lead out of the tree. A directory that cannot be read, the one named on the command line included, is reported and left unchanged, as is a file below it that cannot be opened for reading.

- **`--help`**\
  Show the help and exit (a Wonderland addition).

- **`--version`**\
  Show the version and exit (a Wonderland addition).

## Exit status

The number of failures: one for each ACL chacl could not set or remove, each file it could not list, and each directory it could not read, so `-B` on a missing file returns 2. A usage error or an ACL that is not valid returns 1, and so does output that cannot be written.

## Notes

Linux and Breenix keep ACLs in extended attributes; Breenix keeps them on BreenFS, ext2, ext3, ext4, and tmpfs, and answers EOPNOTSUPP on its other filesystems, as macOS and FreeBSD do everywhere.

## Related

[getfacl(1)](getfacl.md), [setfacl(1)](setfacl.md), acl(5)

[Manual page](../../userland/man/pages/man1/chacl.1) · [All commands](README.md)
