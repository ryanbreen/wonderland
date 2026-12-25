<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/swaplabel.8. Do not edit it by hand. -->

# swaplabel

Show or change the label and UUID of a swap area.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [25 test cases](../../userland/swaplabel/suite).

## Examples

Give a swap area a label.

```sh
swaplabel -L spare /swapfile
```

## Usage

```
swaplabel [-L label] [-U uuid] device
```

With no option, print the label and UUID of the version 1 swap area that [mkswap(8)](mkswap.md) set up on *device*, a regular file or a block device. A missing label or a nil UUID is not printed. With `-L` or `-U`, write the new value into the header in place. The area is found by its SWAPSPACE2 signature at the end of a page of 4, 8, 16, 32, or 64 KiB.

## Options

- **`-L`**, **`--label label`**\
  Give the area this label. A label longer than 15 bytes is shortened, with a warning, and an empty one clears it.

- **`-U`**, **`--uuid uuid`**\
  Give the area this UUID. A value that is not a UUID is reported and left out, and a label given with it is still written.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 on success, and 1 when the device cannot be read or holds no version 1 swap area.

## Related

[mkswap(8)](mkswap.md), swapon(2)

[Manual page](../../userland/man/pages/man8/swaplabel.8) · [All commands](README.md)
