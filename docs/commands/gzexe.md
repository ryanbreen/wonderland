<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/gzexe.1. Do not edit it by hand. -->

# gzexe

Compress executables in place.

Compared with **GNU Gzip 1.13**, the version in Debian 13, in 2 of its [3 test cases](../../userland/gzexe/suite).

## Usage

```
gzexe [-d] FILE...
```

Save each original under its name with a trailing tilde. The replacement uses sh, mktemp, tail, gzip, chmod, and rm to run a private copy on demand. Use a trusted PATH. Those dependencies, files with a set-user-ID or set-group-ID bit, and files that are compressed already are left as they are, with a message and status 0. Other names of a compressed file keep the original.

A symbolic link is refused, which the original replaces with a file. A name that is not a readable regular file gives status 1, and 0 with the original.

## Options

- **`-d`**\
  Restore the executable from the embedded gzip stream.

[Manual page](../../userland/man/pages/man1/gzexe.1) · [All commands](README.md)
