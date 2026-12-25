<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/findfs.1. Do not edit it by hand. -->

# findfs

Locate a filesystem by label or UUID.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 8 of its [11 test cases](../../userland/findfs/suite).

> [!NOTE]
> **Limits:** A device that the caller cannot read does not match.

## Usage

```
findfs [--sysroot DIR] UUID=value | LABEL=value | DEVICE
```

Print the first matching device path. An operand without an equals sign is a device name already and is printed as it is. Search in `/proc/partitions` order. An alternate root uses its own proc/partitions and dev directories and may contain regular images. The devices themselves are read, which takes root on most systems. The table limit is 1 MiB or 4096 devices. Labels are compared byte for byte.

## Options

- **`--sysroot DIR`**\
  Look under an alternate proc and device tree

- **`-h`**, **`--help`**\
  Show this guide

- **`-V`**, **`--version`**\
  Show the version

## Exit status

0 for a device, 1 if none matches, and 2 for wrong usage.

[Manual page](../../userland/man/pages/man1/findfs.1) · [All commands](README.md)
