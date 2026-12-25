<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/accessdb.8. Do not edit it by hand. -->

# accessdb

Show the entries of a manual page index.

Compared with **man-db 2.13.1**, the version in Debian 13, in all of its [6 test cases](../../userland/accessdb/suite).

## Examples

Print what is in an index of manual pages.

```sh
accessdb ~/man/index.db
```

## Usage

```
accessdb [-d] [INDEX]
```

Print each entry of INDEX, a file that [mandb(8)](mandb.md) made, for examining what [apropos(1)](apropos.md) and [whatis(1)](whatis.md) search. The default is `/var/cache/man/index.db`.

Each line has a name in lower case, an arrow, and the entry in quotation marks: the name as it is spelled, or `-` when that is the same, the extension, the section, the modification time in seconds and nanoseconds, the kind, the page it stands for, the preprocessors the page needs, the compression suffix, and the summary, with `-` for an empty field. A name with several entries lists them first, and each entry's line then begins with the name, a tilde, and the extension. The first line shows the version of this layout, which follows other systems' accessdb and is not the layout of the file. [mandb(8)](mandb.md) describes that.

## Options

- **`-d`**, **`--debug`**\
  Show on standard error the configuration that was read.

- **`-?`**, **`-h`**, **`--help`**\
  Show the help and exit.

- **`--usage`**\
  Show the synopsis and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 on success, 1 for a usage error, and 2 when INDEX cannot be read.

## Related

[apropos(1)](apropos.md), [whatis(1)](whatis.md), [mandb(8)](mandb.md)

[Manual page](../../userland/man/pages/man8/accessdb.8) · [All commands](README.md)
