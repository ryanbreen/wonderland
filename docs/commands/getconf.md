<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/getconf.1. Do not edit it by hand. -->

# getconf

Read system and path configuration values.

Compared with **GNU C Library 2.41**, the version in Debian 13, in 8 of its [10 test cases](../../userland/getconf/suite).

## Examples

Print the length that a path can have here.

```sh
getconf PATH_MAX .
```

Build with one job for each processor.

```sh
make -j "$(getconf _NPROCESSORS_ONLN)"
```

## Usage

```
getconf [-v SPEC] NAME [PATH]
getconf [-v SPEC] -a [PATH]
```

Print the value of a limit or an option. A limit that depends on the file system, such as `NAME_MAX`, needs a path, and the others take none. A name without a value here is `undefined`. All 322 names of the original are known, and a few of POSIX.1-2024 and of C, such as `LONG_MAX`, which `-a` leaves out.

## Options

- **`-a`**, **`--all`**\
  List the original's names with their values. A name without one has an empty value. The path is / if none is given.

- **`-v SPEC`**\
  Name a programming environment, such as `POSIX_V7_LP64_OFF64`. The values are always those of the 64-bit environment, `LP64_OFF64`, since there is no other one. As with the original, any name does.

## Values

On Linux these follow the running system, and the process that asks:

- **`ARG_MAX`**\
  A fourth of the soft limit on the stack, but at least 128 KiB and at most 6 MiB.

- **`OPEN_MAX`**, **`CHILD_MAX`**, **`SIGQUEUE_MAX`**\
  The soft limits on open files, processes, and queued signals.

- **`_NPROCESSORS_ONLN`**, **`_NPROCESSORS_CONF`**\
  The processors that are on, and all that the system has. A process that may use only some of them gets the same numbers, as with the original; [nproc(1)](nproc.md) counts those that it may use.

- **`LINK_MAX`**, **`FILESIZEBITS`**, **`POSIX_ALLOC_SIZE_MIN`**, **`and the like`**\
  These follow the type and the blocks of the file system. `LINK_MAX` is 127 where the type does not tell. FILESIZEBITS is 64, and 33 on FAT, where the original has 32 for many file systems that hold larger files.

- **`LEVEL1_DCACHE_LINESIZE`**, **`and the other names of caches`**\
  What `/sys` has for the first processor. On ARM64 the size of a line of the first caches comes from the processor when `/sys` does not have it, and any other unknown value is 0.

- **`GNU_LIBC_VERSION`**, **`GNU_LIBPTHREAD_VERSION`**\
  The version of the GNU C library in the system's library folders, which a program linked with it uses. Without that library the value is undefined, so a script can tell by it which programs run here. getconf itself does not use that library.

Other names on Linux, such as `ATEXIT_MAX`, `NL_ARGMAX`, and `PTHREAD_STACK_MIN`, are properties of the C library that programs are built with. They have the values of the GNU C library in Debian 13.

On other systems the values are those of the system's own C library, and names that it does not know are undefined. `MB_LEN_MAX` is 4 on Breenix, as many bytes as a character of UTF-8 can have. The names that start with LFS, XBS5, and `POSIX_V6` are constants there too: a file offset has 64 bits without any flag for the compiler.

## Exit status

2 for a wrong use or an unknown name, 3 when the path cannot be read, and 1 when the value cannot be written.

## Related

[nproc(1)](nproc.md), [prlimit(1)](prlimit.md), [xargs(1)](xargs.md)

[Manual page](../../userland/man/pages/man1/getconf.1) · [All commands](README.md)
