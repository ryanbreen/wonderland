<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/manpath.5. Do not edit it by hand. -->

# manpath

Configuration of the manual page path.

## Description

`/etc/manpath.config` says where the manual pages are, for [man(1)](man.md), [apropos(1)](apropos.md), [whatis(1)](whatis.md), [manpath(1)](manpath.md), [mandb(8)](mandb.md), and [catman(8)](catman.md). Each user may have a file of the same form, `~/.manpath`, which is read first.

A line has a keyword and its values, with blanks between them. Blank lines and lines that begin with # are ignored. Any other line that is not one of these is an error.

- **`MANDATORY_MANPATH hierarchy`**\
  This hierarchy is always part of the path, after those that PATH gives.

- **`MANPATH_MAP directory hierarchy`**\
  When this directory is in PATH, this hierarchy is part of the path. A directory may have several lines.

- **`MANDB_MAP hierarchy [cache]`**\
  Keep the hierarchy's index and its formatted pages in this cache directory, or in the hierarchy itself without one. A hierarchy without a line has them in it too. In `/etc/manpath.config`, the line also makes this one of the system's hierarchies, whose index only the superuser updates. A directory in the hierarchy for a language, such as fr, has its own in the directory of that name in the cache.

- **`SECTION section ...`**\
  The order of the sections for [catman(8)](catman.md).

- **`DEFINE name value`**\
  Accepted for compatibility. This project's programs do their own formatting and have nothing to define.

- **`MINCATWIDTH`**, **`MAXCATWIDTH`**, **`CATWIDTH`**, **`NOCACHE`**\
  Accepted for compatibility.

## Defaults

A system without `/etc/manpath.config` behaves as if it had this one:

```
MANDATORY_MANPATH /usr/share/man
MANDATORY_MANPATH /usr/local/share/man
MANPATH_MAP /bin /usr/share/man
MANPATH_MAP /usr/bin /usr/share/man
MANPATH_MAP /sbin /usr/share/man
MANPATH_MAP /usr/sbin /usr/share/man
MANPATH_MAP /usr/local/bin /usr/local/share/man
MANPATH_MAP /usr/local/sbin /usr/local/share/man
MANDB_MAP /usr/share/man /var/cache/man
MANDB_MAP /usr/local/share/man /var/cache/man/local
```

## Index

Each hierarchy's index is the file index.db in its cache directory. [mandb(8)](mandb.md) makes it, and describes its format.

## Files

- **`/etc/manpath.config`**\
  The system's configuration.

- **`~/.manpath`**\
  A user's configuration.

## Related

[manpath(1)](manpath.md), [catman(8)](catman.md), [mandb(8)](mandb.md)

[Manual page](../../userland/man/pages/man5/manpath.5) · [All commands](README.md)
