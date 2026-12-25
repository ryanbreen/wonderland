<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/uname.1. Do not edit it by hand. -->

# uname

Show kernel and machine information.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 3 of its [7 test cases](../../userland/uname/suite).

## Examples

Print the kernel's name, its release, and the type of processor.

```sh
uname -srm
```

## Usage

```
uname [OPTION]...
```

Print selected fields in a fixed order. With no selection print the kernel name.

## Options

- **`-a`**, **`-A`**\
  Include all known fields or use a labeled line for each field.

- **`-s`**, **`--sysname`**, **`-n`**, **`-r`**, **`--release`**, **`-v`**\
  Select kernel name, node name, release and version.

- **`-m`**, **`-p`**, **`-i`**, **`-o`**\
  Select machine, processor, hardware platform and operating system. A specifically requested missing value appears as unknown.

## Related

[arch(1)](arch.md)

[Manual page](../../userland/man/pages/man1/uname.1) · [All commands](README.md)
