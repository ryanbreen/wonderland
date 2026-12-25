<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/mkswap.8. Do not edit it by hand. -->

# mkswap

Set up a swap area on a file or a disk.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [63 test cases](../../userland/mkswap/suite).

## Examples

Make a file of 64 MiB for swapping.

```sh
mkswap -F -s 64M /swapfile
```

## Usage

```
mkswap [options] device [size]
```

Write a version 1 swap header to the first page of *device*, a regular file or a block device, so that swapon(2) can use it. The header holds the number of the last usable page, a UUID, and an optional label, and the page ends with the signature SWAPSPACE2. The first 1024 bytes of the device, kept for boot code, are cleared unless the device holds a partition table or a Sun or BSD disk label and `-f` is not given. Old swap signatures, and the signatures of other file systems that the probe finds, are cleared first. The rest of the device is left as it is. A device that is mounted or in use is refused, and so is an image file behind a mounted loop device, with `-f` too. An image is looked at once more right before the first write, after any wait for a lock.

The area covers the whole device, or the first *size* KiB of it. It must hold at least ten pages. A file mode that lets other users read or write a swap file draws a warning, as do holes in it, which the kernel may refuse.

## Options

- **`-c`**, **`--check`**\
  Read every page of a block device first, print how many cannot be read, and record them in the header, so that the kernel does not use them. There is room for 637 with pages of 4096 bytes. With more, and with fewer than 10 good pages, no area is made. For a regular file this only warns. It cannot be used with `-q`.

- **`-f`**, **`--force`**\
  Allow a size larger than the device, and clear the boot sectors of a partitioned device.

- **`-p`**, **`--pagesize size`**\
  Use pages of *size* bytes, a power of two of at least 2048, in place of the system's.

- **`-L`**, **`--label label`**\
  Label the area. Labels longer than 15 bytes are shortened.

- **`-v`**, **`--swapversion n`**\
  The header version. Only 1 is supported.

- **`-U`**, **`--uuid uuid`**\
  The area's UUID: a UUID, clear for the nil UUID, random (the default), or time for a time-based UUID.

- **`-e`**, **`--endianness order`**\
  Write the header in native, little, or big byte order.

- **`-o`**, **`--offset offset`**\
  Start the area *offset* bytes into the device.

- **`-F`**, **`--file`**\
  Create the file before setting it up. With `-s`, it is written out as zeros, with mode 0600, and must not exist yet.

- **`-s`**, **`--size size`**\
  The size of the file that `-F` creates. K, M, G, and T suffixes multiply by powers of 1024.

- **`-q`**, **`--quiet`**\
  Print only errors.

- **`--verbose`**\
  List where each hole in a swap file starts.

- **`--lock[=mode]`**\
  Take an exclusive flock(2) lock on the device first: yes (the default for the option) waits for it, nonblock fails at once, and no takes none. The environment variable `LOCK_BLOCK_DEVICE` sets the mode when the option is absent.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 when the area is set up, and 1 on any error.

## Related

[swaplabel(8)](swaplabel.md), swapon(2)

[Manual page](../../userland/man/pages/man8/mkswap.8) · [All commands](README.md)
