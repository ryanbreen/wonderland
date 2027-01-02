<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/install.1. Do not edit it by hand. -->

# install

Copy files with selected permissions and ownership.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 48 of its [52 test cases](../../userland/install/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Copy a file to a place whose directories may not exist yet, with these permissions.

```sh
install -D -m 644 guide share/doc/guide
```

## Usage

```
install [OPTION]... SOURCE... DEST
```

Install a file with mode 755 unless another mode is given. In directory mode every operand names a directory to create. A symbolic mode starts from no permissions. A directory that is there already keeps the bits that the mode does not name. A copy, such as `g=u`, copies from the clauses before it and not from that directory, so alone it takes the group's permissions away.

## Options

- **`-d`**, **`-D`**\
  Create directories with `-d`. For file copies use `-D` to make missing parent directories.

- **`-m MODE`**, **`-o OWNER`**, **`-g GROUP`**\
  Set permissions, owner, and group on the result.

- **`-C`**, **`-p`**, **`-c`**\
  Skip equivalent files with `-C` or retain source times with `-p`. Lowercase `-c` accepts the usual copy behavior. With a MODE that has set-ID or sticky bits, `-C` has no effect, and install warns of that.

- **`-s`**, **`--strip`**, **`--strip-program=PROGRAM`**\
  Run [strip(1)](strip.md) on each new file, or PROGRAM instead, with the file's name as its one argument. Install fails, and removes the new file, when the program does. An existing file at DEST stays until then, and the name that the program gets is a temporary one beside it.

- **`-t DIR`**, **`-T`**\
  Use DIR as the destination directory or treat DEST as the exact output name.

- **`-b`**, **`--backup[=CONTROL]`**, **`-S TEXT`**\
  Save replaced entries. Choose simple or numbered backups. A `-b` or `--backup` without CONTROL keeps the kind that an earlier one chose. Set the simple suffix with `-S`.

- **`-v`**, **`--verbose`**\
  Name each file when its copy begins, and each directory that is made. When nobody reads these lines any more, as after a pipe to [head(1)](head.md), install completes the file that it is at and then ends.

- **`--debug`**\
  Report each operation as `-v` does, and add how the contents were copied. With `--debug` install copies with plain reads and writes, so that line always says no.

## Environment

- **`LC_ALL`**, **`LC_MESSAGES`**, **`LANG`**, **`LANGUAGE`**\
  The first of `LC_ALL`, `LC_MESSAGES`, and LANG that is not empty names the language of messages and of `--help`. LANGUAGE can then name several, as in de:fr, and they are tried in turn. Messages are in English in C, POSIX, C.UTF-8, and English, and where no translation is installed. `--version` and this page are always in English.

## Limits

On FreeBSD and macOS a new directory always takes the group of its parent, and so does everything made in it. A set-group-ID bit of the parent has no meaning there, and a directory that install makes does not get it.

The `-C` option conflicts with `-p` and with `-s`. When a directory cannot be made, the message says why. A link that leads to the source stays as it is, and so does a file at DEST when the source cannot be read. When install fails, as when strip does or the owner cannot be given, an earlier file at DEST stays as it was, also with `-b`. The original leaves the new file there with mode 600, or only the backup when strip fails. A backup that would replace a file that the same command just installed is refused, as in install `-b` x/f\~ x/f DIR where DIR has an f; the original replaces it. Two names that the file system takes for one, such as Case and case, are as in [cp(1)](cp.md). When another program puts a file at DEST during the copy with `-b`, install fails, and leaves that file and the backup, with the limits that [cp(1)](cp.md) names for FreeBSD and NFS. Wonderland sets no security labels. With `-s`, the program works on the file's name. Afterward, install gives the owner and mode only to a regular file of its own user with no other name, and fails otherwise. That does not tell what somebody else put there meanwhile, so do not use `-s` in a directory that others can change. `-Z` has no effect and `--context=LABEL` gives a warning. `--preserve-context` also warns and is ignored.

## Related

[cp(1)](cp.md), [mkdir(1)](mkdir.md), [chmod(1)](chmod.md)

[Manual page](../../userland/man/pages/man1/install.1) · [All commands](README.md)
