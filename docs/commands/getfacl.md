<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/getfacl.1. Do not edit it by hand. -->

# getfacl

Show the access control lists of files.

Compared with **acl 2.3.2**, the version in Debian 13, in all of its [28 test cases](../../userland/getfacl/suite).

## Examples

Show who may do what with a file.

```sh
getfacl file
```

Do the same for a tree, without the comments.

```sh
getfacl -R -c dir
```

## Usage

```
getfacl [-aceEsRLPtpndvh] file ...
```

For each *file*, getfacl prints its name, owner, and group, then its access control list (ACL), and for a directory its default ACL, in the long text form of acl(5), one entry a line:

```
# file: somedir
# owner: lisa
# group: staff
# flags: -s-
user::rwx
user:joe:rwx	#effective:r-x
group::r-x
mask::r-x
other::r-x
default:user::rwx
default:group::r-x
default:other::---
```

The flags line shows the set-user-ID, set-group-ID, and sticky bits, and appears only when one is set. An entry that the mask limits to fewer permissions than it names is followed by its effective permissions, after a tab, or on a terminal after the tabs that bring them near column 40. A blank line follows each file.

A file whose filesystem keeps no ACL, or on a host without ACLs, shows the three entries its permission bits give. A *file* of `-` reads the names of the files from the standard input, one a line. Leading slashes are removed from the names shown, with a warning, unless `-p` is given, and a leading `./` is dropped. In a name shown, a backslash is written as two. A blank at either end and each other control character is written as a backslash and three octal digits (`report\040` for “`report` ”), so `setfacl --restore` reads back the same name.

## Options

- **`-a`**, **`--access`**\
  Show the access ACL. With neither `-a` nor `-d`, both lists are shown.

- **`-d`**, **`--default`**\
  Show the default ACL; alone, its entries have no `default:` prefix.

- **`-c`**, **`--omit-header`**\
  Leave out the comment lines.

- **`-e`**, **`--all-effective`**\
  Show the effective permissions of every entry the mask limits.

- **`-E`**, **`--no-effective`**\
  Show no effective permissions.

- **`-s`**, **`--skip-base`**\
  Pass over files whose ACL has only the three base entries.

- **`-R`**, **`--recursive`**\
  List the files in each directory too, in the order the directory gives them.

- **`-L`**, **`--logical`**\
  Follow symbolic links found while walking a directory.

- **`-P`**, **`--physical`**\
  Follow no symbolic links: a link named on the command line is passed over. By default, a link named on the command line is followed and a link found while walking is passed over.

- **`-t`**, **`--tabular`**\
  Show the access and default ACLs side by side, one row per entry, with the owner and owning group's tags in capitals and each permission the mask takes away in capitals.

- **`-p`**, **`--absolute-names`**\
  Keep leading slashes.

- **`-n`**, **`--numeric`**\
  Show user and group IDs rather than names.

- **`--one-file-system`**\
  Do not walk into other filesystems.

- **`-v`**, **`--version`**\
  Show the version and exit.

- **`-h`**, **`--help`**\
  Show the help and exit.

## Exit status

0 on success, 1 when a file cannot be read or the output cannot be written, and 2 for a usage error. The original getfacl returns 0 when its output is lost, for example on a full disk.

## Notes

Linux and Breenix keep ACLs in the `system.posix_acl_access` and `system.posix_acl_default` extended attributes; Breenix keeps them on BreenFS, ext2, ext3, ext4, and tmpfs, and answers EOPNOTSUPP on its other filesystems. macOS and FreeBSD keep other kinds of ACL, which getfacl does not show.

## Related

[setfacl(1)](setfacl.md), [chacl(1)](chacl.md), acl(5)

[Manual page](../../userland/man/pages/man1/getfacl.1) · [All commands](README.md)
