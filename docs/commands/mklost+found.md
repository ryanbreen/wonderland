<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/mklost+found.8. Do not edit it by hand. -->

# mklost+found

Prepare a recovery directory.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in all of its [2 test cases](../../userland/mklost-found/suite).

## Usage

```
mklost+found
```

Run in the root of a mounted filesystem. Create lost+found with mode 0700 and briefly populate it with temporary entries. Removing those entries leaves directory space on ext2 for a later filesystem check. An existing directory is left untouched and causes an error.

[Manual page](../../userland/man/pages/man8/mklost+found.8) · [All commands](README.md)
