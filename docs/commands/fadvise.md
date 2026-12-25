<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/fadvise.1. Do not edit it by hand. -->

# fadvise

Advise the kernel about file access.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [2 test cases](../../userland/fadvise/suite).

## Usage

```
fadvise [-a ADVICE] [-o OFFSET] [-l LENGTH] FILE | -d FD
```

Pass normal, random, sequential, willneeded, dontneed (the default), or noreuse to the kernel. Offsets and lengths accept byte counts with suffixes such as K, KiB, and KB. A zero length extends through the end of the file. Use `-d` for an inherited descriptor.

## Options

```
-d ARG, --fd ARG
-a ARG, --advice ARG
-o ARG, --offset ARG
-l ARG, --length ARG
-h, --help
-V, --version
```

[Manual page](../../userland/man/pages/man1/fadvise.1) · [All commands](README.md)
