<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/chcon.1. Do not edit it by hand. -->

# chcon

Change the SELinux security context of files.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [29 test cases](../../userland/chcon/suite).

## Examples

Give a tree of files the type that a web server may read.

```sh
chcon -R -t httpd_sys_content_t /srv/www
```

## Usage

```
chcon [options] context file ...
chcon [options] [-u user] [-r role] [-t type] [-l range] file ...
chcon [options] --reference=rfile file ...
```

Give each *file* a security context: the whole *context*, the context of *rfile*, or its current context with the parts that `-u`, `-r`, `-t`, and `-l` name replaced. A context is *user*:*role*:*type*\[:*range*], kept in the file's security.selinux extended attribute (xattr(7)). A file without one cannot take a partial context.

Breenix has no SELinux. As on a Linux kernel without it, the attribute is kept like any other in the security namespace, and writing it needs privilege, so an unprivileged caller is refused. Other hosts have no such attribute: their files read as unlabeled, and setting a context is not supported.

## Options

- **`--dereference`**\
  Affect the file a symbolic link names. This is the default.

- **`-h`**, **`--no-dereference`**\
  Affect symbolic links themselves.

- **`-u`**, **`--user user`**\
  Set the user part.

- **`-r`**, **`--role role`**\
  Set the role part.

- **`-t`**, **`--type type`**\
  Set the type part.

- **`-l`**, **`--range range`**\
  Set the range part, which may hold colons.

- **`--reference=rfile`**\
  Use the context of *rfile*.

- **`--preserve-root`**\
  Refuse to operate recursively on /, named or reached through a symbolic link, and to change it through a link that the walk does not enter.

- **`--no-preserve-root`**\
  Do not treat / specially. This is the default.

- **`-R`**, **`--recursive`**\
  Operate on directories and their contents, contents first.

- **`-H`**\
  With `-R`, follow symbolic links to directories given on the command line.

- **`-L`**\
  With `-R`, follow every symbolic link to a directory.

- **`-P`**\
  With `-R`, follow no symbolic link. This is the default.

- **`-v`**, **`--verbose`**\
  Name each file before changing it.

- **`--help`**\
  Show the help and exit.

- **`--version`**\
  Show the version and exit.

## Exit status

0 when every file is changed, and 1 otherwise.

## Related

[runcon(1)](runcon.md), [getfattr(1)](getfattr.md), xattr(7)

[Manual page](../../userland/man/pages/man1/chcon.1) · [All commands](README.md)
