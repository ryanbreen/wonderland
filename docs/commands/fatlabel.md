<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/fatlabel.8. Do not edit it by hand. -->

# fatlabel

Show or change the label or volume ID of a FAT file system.

Compared with **dosfstools 4.2**, the version in Debian 13, in all of its [19 test cases](../../userland/fatlabel/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
fatlabel [OPTIONS] DEVICE [NEW]
```

Show the label of the FAT file system in a block device or an image file, or change it to NEW.

A label has up to 11 characters. It does not begin with a blank, and has none of the characters \* ? . , ; : / \\ | + = \< > \[ ] and ". A label with lowercase letters is written, with a warning, because some systems do not show it right. The label stands in the boot sector and in the root directory, and both are changed.

## Options

- **`-i`**, **`--volume-id`**\
  Show or change the volume ID instead, a hexadecimal number of 32 bits

- **`-r`**, **`--reset`**\
  Remove the label. With `-i`, make a new volume ID at random

- **`-c`**, **`--codepage=N`**\
  DOS code page of the label (850). [mkfs.fat(1)](mkfs.fat.md) lists the pages

- **`-h`**, **`--help`**\
  Show a short guide

- **`-V`**, **`--version`**\
  Show the version

## Environment

- **`SOURCE_DATE_EPOCH`**\
  Time of the entry of the label, and with `-i` `-r` the new volume ID, in seconds since 1970 UTC

## Exit status

0 for success, 6 if the device cannot be opened, and 1 for any other failure.

## Limits

A device that is mounted or in use is not changed. The reference changes it while the kernel does.

Other damage does not stop it: where the copies of the FAT differ outside of the root directory, or the FAT32 backup boot sector has no valid place, the reference refuses, and this works on the volume. A FAT32 volume whose boot sector has a number of entries for a root directory in front of the clusters is refused. A valid backup gets the same label and volume ID. [fsck.fat(8)](fsck.fat.md) repairs the rest.

In the code pages of East Asia, the second byte of a character can be that of one of the signs that no label may have, such as U+C55E in page 1361 and U+8868 in page 932. Such a label is refused, as in the reference.

The label on the command line, and the one that is shown, are UTF-8 in every locale. Characters that move the cursor, are not seen, or change the direction of the text are shown as \\ooo, one for each byte.

A label is not written to a cluster of the root directory of FAT32 that a file has too, or another directory. To know that, every directory is read first, and one that is unreadable stops the change. [fsck.fat(8)](fsck.fat.md) gives each its own clusters.

A boot sector with a volume ID but no label, as DOS 3.4 made it, keeps the ID when it gets a label, and `-i` shows it. The reference shows 0, and writes 0. Entries of deleted files behind the end of the root directory stay out of sight when a label is added there.

## Related

[fsck.fat(8)](fsck.fat.md), [mkfs.fat(1)](mkfs.fat.md)

[Manual page](../../userland/man/pages/man8/fatlabel.8) · [All commands](README.md)
