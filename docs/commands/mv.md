<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/mv.1. Do not edit it by hand. -->

# mv

Rename files or move them between directories.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [48 test cases](../../userland/mv/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Rename a file, ask before replacing another, and say what was done.

```sh
mv -iv draft report
```

Move the files that are not in the archive yet, and fail if one was there.

```sh
mv --update=none-fail *.log /srv/archive/
```

## Usage

```
mv [OPTION]... SOURCE... DEST
```

With several sources DEST must be a directory. Across filesystems the move copies data before removing the source.

## Options

- **`--no-copy`**\
  Fail if the move cannot be done by renaming.

- **`--exchange`**\
  Give SOURCE and DEST each other's names in one step, whatever kinds of file they are. Both must exist, on one file system that can do this. Use `-T` when DEST is a directory that is to change places itself.

- **`-i`**, **`-n`**, **`-f`**\
  Prompt before overwriting, leave existing files alone or force replacement. [rm(1)](rm.md) says which answers are a yes. The last of the three counts.

- **`-u`**, **`--update[=WHEN]`**\
  Replace only older files by default. Choose all, none, or none-fail to replace unconditionally, skip, or fail on a skip. The last `--update` or `-u` counts, wherever it stands. With none or none-fail, neither `-f` nor `-i` makes mv replace a file, and with `-n` no `--update` does.

- **`--strip-trailing-slashes`**\
  Trim slashes from the ends of source names, and from DEST unless it is a directory. So a link that DEST names with a slash gives way itself. Only slashes go: a name that ends in /. still asks for a directory. What is no directory cannot get a new name when either name had a slash.

- **`-t DIR`**, **`-T`**\
  Use DIR as the destination directory or treat DEST as the exact output name.

- **`-b`**, **`--backup[=CONTROL]`**, **`-S TEXT`**\
  Save replaced entries. Choose simple or numbered backups. A `-b` or `--backup` without CONTROL keeps the kind that an earlier one chose. Set the simple suffix with `-S`. The backup also makes room for a directory where a file was, and for a file where a directory was. A backup that would replace or move a link through which SOURCE was named is refused; the original then loses the link.

- **`-v`**, **`--verbose`**\
  Report each completed operation. When nobody reads these lines any more, as after a pipe to [head(1)](head.md), mv completes the move that it is at and then ends.

- **`--debug`**\
  Report each operation as `-v` does, say which files were skipped, and add how the contents were copied. With `--debug` a move across filesystems copies with plain reads and writes, so that line always says no. A directory that moves is one operation, without that line.

## Environment

- **`LC_ALL`**, **`LC_MESSAGES`**, **`LANG`**, **`LANGUAGE`**\
  The first of `LC_ALL`, `LC_MESSAGES`, and LANG that is not empty names the language of messages and of `--help`. LANGUAGE can then name several, as in de:fr, and they are tried in turn. Messages are in English in C, POSIX, C.UTF-8, and English, and where no translation is installed. `--version` and this page are always in English.

## Limits

UFS, the usual file system of FreeBSD, cannot give two files each other's names in one step. There `--exchange` fails, says that the operation is not supported, and changes nothing.

A file that another program puts at DEST during the move counts as one that was there, so `-n`, `-i`, `-u`, `-b`, and `--update` decide about it, and numbered backups save it too. A simple backup has one name, and the file that was at DEST before has it then, so mv fails and leaves all three files. When mv `-v` had named the files of a directory already, a message says that this copy is removed. The original replaces a file that comes during the move. FreeBSD and some file systems, such as NFS, cannot rename a file only where the new name is free. There mv looks at DEST once more just before it renames, and replaces a file that comes after that look. Numbered backups that several programs make of one name at the same moment get a number each.

A move to another file system copies into a new directory beside DEST, whose name begins with `.bu-copy-`, and renames the copy when it is whole. After an error, or a signal such as that of `Ctrl-C`, mv removes that directory, gives the file that was at DEST its name back if `-b` had made it a backup, and the source stays; the original leaves the part of the copy at DEST. mv does so for SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGALRM, SIGPIPE, SIGUSR1, SIGUSR2, SIGXCPU, SIGXFSZ, SIGVTALRM, and SIGPROF. When another signal, such as SIGKILL, or a power failure ends mv, the source is whole, but the directory stays too, and you can remove it. With `-b`, the old file then has only the name of its backup, and nothing has the name DEST.

A move to another file system copies extended attributes and access control lists. On FreeBSD it does not copy the lists, and only the extended attributes of the user namespace go along. File flags, chflags(1), are not copied on any system. Where the other one keeps no extended attributes, mv says that they are lost and goes on; the original says nothing. When one cannot be copied for another reason, such as a full file system or a directory that refuses attributes, mv fails and the source stays; the original gives a message and removes it. Only an attribute that the system keeps for itself, such as a capability when you are not root, is left out with a message. Where it keeps no access control lists, mv says so, and gives the file's group only what the list allowed it. The original gives it all that the list's mask allows. Where the group cannot go along, the new group and others get only the permissions that both had, and the original gives the new group all that the first one had. A backup that would replace a file that the same command just moved is refused; the original replaces it.

Some file systems take two names for one, such as Case and case, or the two forms of an accented letter. mv asks the file system about that. When two files of one command would get one place there, or the file system does not answer, mv fails and the second stays where it is. When both are in a directory that moves to such a file system from another, that whole directory stays. mv Case case changes how the name is written, where the file system keeps the new form. Where it does not, mv says that both are the same file. The short names of FAT are as in [cp(1)](cp.md).

Combining `--backup` with `--exchange`, `--no-clobber`, or an `--update` of none or none-fail fails, and so does an unknown CONTROL, and nothing moves. Where DEST does not exist, the original moves the file first and then fails, except with `--exchange`.

With `-i`, mv does not ask about a move that fails in any case, such as a directory over a file. The original asks first. When `--exchange` lacks one of the two files, the message says so, and that of the original gives an unknown error.

Wonderland sets no security labels. `-Z` has no effect and `--context=LABEL` gives a warning.

## Related

[cp(1)](cp.md), [ln(1)](ln.md)

[Manual page](../../userland/man/pages/man1/mv.1) · [All commands](README.md)
