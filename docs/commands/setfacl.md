<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/setfacl.1. Do not edit it by hand. -->

# setfacl

Change the access control lists of files.

Compared with **acl 2.3.2**, the version in Debian 13, in all of its [80 test cases](../../userland/setfacl/suite).

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [ACL entries](#acl-entries) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

Let lisa read a file.

```sh
setfacl -m u:lisa:r file
```

Limit what all but the owner and others may do.

```sh
setfacl -m m::rx file
```

Take the entry of a group away.

```sh
setfacl -x g:staff file
```

Give a file the same list as another one.

```sh
getfacl file1 | setfacl --set-file=- file2
```

## Usage

```
setfacl [-bkndRLP] {-m|-M|-x|-X ...} file ...
setfacl [-P] --restore=file
```

setfacl changes the access control lists (ACLs) of files and directories. Commands come before the files they apply to, in order; a command after a file starts a new list for the files after it. A *file* of `-` reads the names of the files from the standard input, one a line.

Unless a mask entry is given, or `-n`, the mask of each ACL a command changes is set to the union of the permissions of the named users, the owning group, and the named groups. A default ACL that gets an entry takes the owner, owning group, and other entries it lacks from the access ACL.

An access ACL of only the three base entries is written with chmod(2), keeping the set-user-ID, set-group-ID, and sticky bits, so it can be written where the filesystem keeps no ACL. Any other ACL is written as the ACL attribute, which such a filesystem refuses.

## Options

- **`-m`**, **`--modify acl`**\
  Add or change the entries.

- **`-M`**, **`--modify-file file`**\
  Add or change the entries in *file*, one a line, where `#` starts a comment, as getfacl writes them; `-` is the standard input.

- **`-x`**, **`--remove acl`**\
  Remove the entries; removing an absent entry is not an error.

- **`-X`**, **`--remove-file file`**\
  Remove the entries in *file*.

- **`--set acl`**\
  Replace the access ACL with the entries, and the default ACL with the default entries if there are any.

- **`--set-file file`**\
  The same, from *file*.

- **`-b`**, **`--remove-all`**\
  Remove every entry but the three base entries, and the default ACL. The group keeps only those rights that the mask let it use.

- **`-k`**, **`--remove-default`**\
  Remove the default ACL.

- **`-n`**, **`--no-mask`**\
  Do not recalculate the mask; add one, as the owning group's, only where named entries need it.

- **`--mask`**\
  Recalculate the mask even when one is given.

- **`-d`**, **`--default`**\
  Apply the entries to the default ACL; a `default:` prefix is then an error.

- **`-R`**, **`--recursive`**\
  Apply the commands to the files in each directory too. Default entries go to the directories alone, and the other files get the rest without a message.

- **`-L`**, **`--logical`**\
  Follow symbolic links found while walking a directory.

- **`-P`**, **`--physical`**\
  Follow no symbolic links: a link named on the command line is passed over.

- **`--restore=file`**\
  Set the ACLs, owners, groups, and special bits that *file* gives in the form `getfacl -R` writes, its names' octal escapes decoded. Each file is looked up once, and every change goes to the file found then; a name that ends in / or /. must be a directory's. The owner and group are set first, then the ACLs, and the special bits last. Special bits a block does not name are cleared. When a change fails, the ones before it are undone, so the file keeps its owner, group, ACLs, and mode; an undo that fails is reported with the ACL or owner it could not put back. An owner or group this system does not have is reported, and the file keeps the one it has; the rest of its block is restored, without the set-user-ID bit when the owner is unknown, and without the set-group-ID bit when the group is. With `-P`, a block whose path has a symbolic link in it, as its last name or as a directory on the way, is passed over; each name is looked up in the directory opened before it.

- **`--test`**\
  Change nothing; for each file print its name and the access and default ACLs it would get, in the short text form, with `*` for a list that would not change. The owner, group, and special bits of a `--restore` are not shown or checked.

- **`-v`**, **`--version`**\
  Show the version and exit.

- **`-h`**, **`--help`**\
  Show the help and exit.

## ACL entries

Entries are separated by commas, with blanks allowed beside the colons:

- **`[d[efault]:][u[ser]:]uid[:perms]`**\
  A named user, or the owner when *uid* is empty.

- **`[d[efault]:]g[roup]:gid[:perms]`**\
  A named group, or the owning group when *gid* is empty.

- **`[d[efault]:]m[ask][:][:perms]`**\
  The mask.

- **`[d[efault]:]o[ther][:][:perms]`**\
  Others.

A *uid* or *gid* is a number or a name, and a name of digits alone is read as a number; a backslash and three octal digits stand for a byte. *perms* are the letters r, w, and x, each at most once, and dashes, which are ignored, or one octal digit. X grants execute to a directory or a file that some entry may already execute. Entries to set need *perms*; entries to remove take none.

## Exit status

0 on success, 1 when a file cannot be changed, its new ACL is not valid, a backup names an owner or group that does not exist, a directory cannot be read, or the output cannot be written, and 2 for a usage error or an ACL argument or file that cannot be read.

## Notes

Linux and Breenix keep ACLs in extended attributes, and there only the owner or root may set one, and a default ACL needs a directory. Breenix keeps them on BreenFS, ext2, ext3, ext4, and tmpfs, and answers EOPNOTSUPP on its other filesystems. macOS and FreeBSD answer EOPNOTSUPP for every ACL attribute.

On Linux with `/proc` mounted, `--restore` needs no permission to read a file; elsewhere it reports a file it cannot open for reading and leaves it unchanged.

The original setfacl is quieter when a restore is not complete. It says nothing about an unknown owner or group, returns 0, and still sets the set-user-ID and set-group-ID bits, which then lend the rights of whoever has the file; when the owner cannot be changed it reports that and sets the mode all the same. It also returns 0 when the output of `--test` is lost.

## Related

[getfacl(1)](getfacl.md), [chacl(1)](chacl.md), [chmod(1)](chmod.md), acl(5)

[Manual page](../../userland/man/pages/man1/setfacl.1) · [All commands](README.md)
