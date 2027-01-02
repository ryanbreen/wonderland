<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/mkfifo.1. Do not edit it by hand. -->

# mkfifo

Create named pipes.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [11 test cases](../../userland/mkfifo/suite).

> [!NOTE]
> **Limits:** Wonderland sets no security labels. `-Z` has no effect and `--context=LABEL` gives a warning.

## Examples

Make a named pipe that only you can use.

```sh
mkfifo -m 600 events
```

## Usage

```
mkfifo [-m MODE] NAME...
```

Create a FIFO at each path. A writer and reader can then open the same name to exchange a byte stream. An existing path causes an error.

## Options

- **`-m`**, **`--mode=MODE`**\
  Set permissions with an octal or symbolic mode. They count also where a default access control list, acl(5), gives fewer.

## Related

[mknod(1)](mknod.md)

[Manual page](../../userland/man/pages/man1/mkfifo.1) · [All commands](README.md)
