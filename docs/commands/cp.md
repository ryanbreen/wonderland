<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/cp.1. Do not edit it by hand. -->

# cp

Copy files or directory trees.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 111 of its [112 test cases](../../userland/cp/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Copy a directory with all of its attributes, and keep its path: this makes backup/src/data.

```sh
cp -a --parents src/data backup/
```

Ask before replacing a file.

```sh
cp -i report.txt ~/Documents/
```

Copy only the files that are newer than their copies.

```sh
cp -ruv photos/ /mnt/backup/
```

## Usage

```
cp [OPTION]... SOURCE... DEST
```

Copy one file to a new name or collect sources in a directory. A directory source requires recursion.

## Options

- **`-R`**, **`-r`**, **`-a`**\
  Descend into directories. Archive mode also keeps links and file attributes.

- **`-P`**, **`-H`**, **`-L`**\
  Copy links as links, follow operand links only, or follow all links. Use `-d` to retain link relationships without following links. Without any of them, a link is followed, but with `-r` it is copied as a link, unless `-l` is given too: `-rl` makes hard links to the files that symbolic links lead to, and `-al` to the links themselves.

- **`-p`**, **`--preserve[=LIST]`**\
  Keep mode, ownership, and timestamps. LIST can also name links, xattr, or all. The mode includes the access control list, acl(5): a list that the source lacks is taken from the copy, so nobody whom it names keeps access. Extended attributes are copied with xattr, all, and `-a`: a file system that refuses one makes cp fail with xattr, only gives a message with all, and goes unmentioned with `-a`. Use `--no-preserve=LIST` to drop attributes. A copy without the list of its source gives nobody more than each entry of that list does. With `--no-preserve=mode`, new files and directories get the default permissions instead of those of the source.

- **`--parents`**, **`-x`**\
  Recreate the source path under DEST. A directory of that path that is there already keeps its own attributes. Use `-x` to stay on one filesystem.

- **`-l`**, **`-s`**, **`--attributes-only`**\
  Make hard links, make symbolic links or copy metadata without transferring file contents. The source of `--attributes-only` must be readable all the same. A link, or with `-r` a special file, does not take the place of an existing file then: use `--remove-destination`, or `-f` for a link. With `-l` or `-s`, `--attributes-only` changes nothing. Where links are kept too, as with `-a`, and SOURCE is a second name of a file that was copied, an existing file at its destination keeps its contents, and the original makes it a link to the first copy.

- **`--sparse=WHEN`**, **`--reflink[=WHEN]`**\
  Choose auto, always, or never for hole creation. On Linux the kernel copies the contents, and the file system can let the copy share them until one of the two changes, as with `--reflink=auto`. With `--reflink=never` they never share. With `--sparse=never` cp writes every byte itself, so the copy has no holes and shares nothing.

- **`--remove-destination`**, **`--copy-contents`**\
  Unlink the destination first, or read special files during recursion.

- **`--keep-directory-symlink`**\
  With `-r`, when a directory goes where a symbolic link to a directory is, follow that link and copy into the directory. Without it, cp does not replace the link and fails. The version of the original that Debian 13 has does this only with `--copy-contents`, and fails otherwise. A link that the same command made is not followed.

- **`-i`**, **`-n`**, **`-f`**\
  Prompt before overwriting, leave existing files alone or force replacement. [rm(1)](rm.md) says which answers are a yes. The last of `-i` and `-n` counts, and `-f` changes neither.

- **`-u`**, **`--update[=WHEN]`**\
  Replace only older files by default. Choose all, none, or none-fail to replace unconditionally, skip, or fail on a skip. The last `--update` or `-u` counts, wherever it stands. With none or none-fail, `-i` does not ask, and with `-n` no `--update` makes cp replace a file.

- **`--strip-trailing-slashes`**\
  Trim slashes from the ends of source names where DEST is a directory.

- **`-t DIR`**, **`-T`**\
  Use DIR as the destination directory or treat DEST as the exact output name.

- **`-b`**, **`--backup[=CONTROL]`**, **`-S TEXT`**\
  Save replaced entries. CONTROL is none or off, simple or never, existing or nil, or numbered or t, and may be shortened. The last CONTROL counts, and a `-b` or `--backup` without one keeps it. Without any, the variable `VERSION_CONTROL` has it, or else it is existing. Set the simple suffix with `-S`. With `-f` too, cp of a file to its own name makes its backup. If the backup's name is a symbolic link then, cp writes to the file it leads to. This needs exactly that file and that name: a file found under its own name in the DIR that it is copied to is an error, and the backup made before it stays. With `-r` the backup of a file also makes room for a directory. With `-i` too, cp asks before that, and the original does not.

- **`-v`**, **`--verbose`**\
  Name each file when its copy begins, and each one that is removed. When nobody reads these lines any more, as after a pipe to [head(1)](head.md), cp completes the file that it is at, gives the directories around it their attributes, copies nothing more, and ends.

- **`--debug`**\
  Report each operation as `-v` does, say which files were skipped, and add how the contents were copied. With `--debug` this cp copies with plain reads and writes, so that line always says no.

## Environment

- **`LC_ALL`**, **`LC_MESSAGES`**, **`LANG`**, **`LANGUAGE`**\
  The first of `LC_ALL`, `LC_MESSAGES`, and LANG that is not empty names the language of messages and of `--help`. LANGUAGE can then name several, as in de:fr, and they are tried in turn. Messages are in English in C, POSIX, C.UTF-8, and English, and where no translation is installed. `--version` and this page are always in English.

## Limits

A directory cannot be copied into itself: everything but the new copy is copied, and then cp reports the problem and ends with status 1. If the destination was there before, it is part of the source, so its earlier contents are copied into it too.

Two sources that are the same directory are copied once, unless `-L` or `-H` is given.

Bare `--reflink` and `--reflink=always` fail and change nothing. `--preserve=context` is an error, as it is for the original without SELinux.

The attributes that xattr.conf(5) leaves out by default are not copied, but cp does not read `/etc/xattr.conf`. On FreeBSD, access control lists are not copied, and only the extended attributes of the user namespace are. File flags, chflags(1), are not copied on any system.

Where a file system cannot keep an access control list, cp gives the file's group only what the list allowed it, and the original gives it all that the list's mask allows. Where the source has no list and the destination has one, or a new file gets one from its directory's default list, a copy that keeps the mode removes it, and the original leaves it. With `--no-preserve=mode`, a new file in a directory with a default access control list keeps what that list gives it. Where a default list denies the group or others permission to write in a new directory, cp leaves it so, and the original can give it to them.

Where the owner or group of SOURCE cannot be given to the copy, cp drops the set-ID bits, as the original does. It also drops them from a file when `--preserve=mode` is given without ownership and the copy has another owner or group, where the original keeps them. If the group cannot be given with `-p`, the copy's group and others get only the permissions that both had, because each now has other members; the original gives a different group all that the first one had. A directory keeps its sticky bit then, and the original drops it.

While a copy that keeps the mode is written over an existing file, that file is open to its owner alone; the original leaves it as open as it was. An existing directory is closed until the end to those whom the source directory keeps out, and the original leaves that as it was too.

Inside a directory that it made or entered, cp works on that directory itself and not on its name, so nobody can lead the rest of the copy elsewhere by putting a link there. Of a deep tree, cp keeps the innermost directories open, up to 64 of the source and up to 64 of the copy, and fewer when a quarter of ulimit `-n` is less. It finds the outer ones by name when it comes back to them. If another directory or a link has such a name by then, cp leaves out what was still to go there, and fails. When another file takes the name of a new directory during the copy, cp leaves that file alone and fails.

A backup that would replace a file that the same command just made, or an earlier backup of its own, is refused; the original replaces it. So is a backup that would replace or move a link through which SOURCE was named.

Some file systems take two names for one, such as Case and case, or the two forms of an accented letter. cp asks the file system about that. When two files of one command would get one place there, the first copy stays, cp names the second file and leaves it out, and the exit status is 1. When the file system does not answer, cp leaves the second file out too, and says why. Linux also finds a file on a FAT disk by a short name such as LONGNA\~1.TXT, which ls does not show. A SOURCE with that name replaces a file that had it before, as if the name were given in full.

When another program puts a file at DEST while cp makes a backup, cp fails, and leaves that file and the backup. Numbered backups that several programs make of one name at the same moment get a number each, and in the original one can replace another. An error or a signal can leave a part of the copy at DEST, as in the original, and with `-b` the old file then has the name of its backup. FreeBSD and some file systems, such as NFS, cannot rename a file only where the new name is free. There cp looks once more just before it makes the backup, which replaces a file that takes its name after that look.

With several directories, a file of a later one does not go through a link that an earlier one brought, and cp names it and fails. The original writes to the file that the link leads to. `--remove-destination` puts the file in the link's place. Combining `--backup` with `--no-clobber`, or with an `--update` of none or none-fail, fails.

With `-l`, `-s`, `-f`, or `--remove-destination`, what takes the place of a file is made beside it, under a name that begins with `.bu-copy-`, and then gets its name. So a file is still there when the link to replace it cannot be made, as one to another file system. The original removes the file first. With `-al`, a symbolic link does not take the place of an existing file, and in the original it does: add `-f`.

`--parents` replaces an existing file at the top of DEST. The original refuses to after an earlier source for which it made a directory there. An empty DEST is an error, and the original copies the contents of a directory into the current one then.

On Linux, `-u` can copy a file that changed within a few milliseconds of DEST, where the original finds the two times the same and skips it.

Wonderland sets no security labels. `-Z` has no effect and `--context=LABEL` gives a warning.

As in GNU, cp `-R` DIR/ TO copies the folder DIR itself, where the cp of macOS copies what is in it: DIR/. means that in both. On macOS, `-c` is no option, and cp copies the data and does not clone it. The cp of macOS also copies extended attributes, and this one only with `--preserve=xattr`, or with `-a`.

## Related

[mv(1)](mv.md), [install(1)](install.md), [ln(1)](ln.md)

[Manual page](../../userland/man/pages/man1/cp.1) · [All commands](README.md)
