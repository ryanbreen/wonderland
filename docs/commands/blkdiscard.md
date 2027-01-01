<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/blkdiscard.8. Do not edit it by hand. -->

# blkdiscard

Discard a block device's sectors.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [10 test cases](../../userland/blkdiscard/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
blkdiscard [OPTION] ... DEVICE
```

Discard the sectors of DEVICE, every one of them unless `-o` or `-l` narrows the range. The data in the range is lost. blkdiscard acts only on the DEVICE operand, which is required. It opens the device for exclusive use, so a mounted device or one in use is refused unless `-f` is given. When the device holds a partition table or a filesystem signature, blkdiscard names it in a warning first.

## Options

- **`-o`**, **`--offset BYTES`**\
  Start here; a multiple of the sector size. A number may be hexadecimal after 0x and end in K, M, G, KiB, KB, and so on.

- **`-l`**, **`--length BYTES`**\
  Clear this many bytes, stopping at the device's end; a multiple of the sector size.

- **`-p`**, **`--step BYTES`**\
  Clear this much per request; a multiple of the sector size.

- **`-s`**, **`--secure`**\
  Discard securely, so that copies the device keeps are erased too.

- **`-z`**, **`--zeroout`**\
  Write zeros rather than discarding.

- **`-f`**, **`--force`**\
  Open without exclusive access, and so act on a device in use.

- **`-q`**, **`--quiet`**\
  Print no warnings.

- **`-v`**, **`--verbose`**\
  Print each range cleared.

## Exit status

0 on success, 1 on failure, and 2 when the device does not support the operation.

## Where it works

Linux serves the three requests. Breenix has BLKDISCARD, but none of its drivers can discard yet, so blkdiscard ends with status 2 there; it does not yet serve `-s` or `-z`, so those report what the kernel answers. macOS and FreeBSD have none of them.

## Related

[fstrim(8)](fstrim.md)

[Manual page](../../userland/man/pages/man8/blkdiscard.8) · [All commands](README.md)
