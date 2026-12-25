<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ipcmk.1. Do not edit it by hand. -->

# ipcmk

Create interprocess communication objects.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [3 test cases](../../userland/ipcmk/suite).

## Usage

```
ipcmk [-M SIZE] [-Q] [-S COUNT] [-p MODE]
```

Request a shared memory segment (`-M`), a message queue (`-Q`), or a semaphore set (`-S`). Use octal permissions with `-p`. The default is 0644. Named POSIX objects (`-m`, `-q`, and `-s`) require `-n` NAME. Objects outlive this command. Remove unneeded ones with ipcrm.

## Options

```
-M ARG, --shmem ARG
-m ARG, --posix-shmem ARG
-Q, --queue
-q, --posix-mqueue
-S ARG, --semaphore ARG
-s, --posix-semaphore
-n ARG, --name ARG
-p ARG, --mode ARG
-h, --help
-V, --version
```

[Manual page](../../userland/man/pages/man1/ipcmk.1) · [All commands](README.md)
