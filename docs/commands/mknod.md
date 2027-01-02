<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/mknod.1. Do not edit it by hand. -->

# mknod

Create a device entry or named pipe.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [18 test cases](../../userland/mknod/suite).

> [!NOTE]
> **Limits:** Wonderland sets no security labels. `-Z` has no effect and `--context=LABEL` gives a warning.

## Examples

Make a named pipe.

```sh
mknod events p
```

## Usage

```
mknod [-m MODE] NAME TYPE [MAJOR MINOR]
```

Choose p for a FIFO, b for a block device or c or u for a character device. Devices require both numbers, while a FIFO takes neither. Use decimal, a leading zero for octal or 0x for hexadecimal.

## Options

- **`-m`**, **`--mode=MODE`**\
  Set permissions with an octal or symbolic mode. They count also where a default access control list, acl(5), gives fewer.

## Related

[mkfifo(1)](mkfifo.md)

[Manual page](../../userland/man/pages/man1/mknod.1) · [All commands](README.md)
