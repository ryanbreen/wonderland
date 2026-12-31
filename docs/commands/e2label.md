<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/e2label.8. Do not edit it by hand. -->

# e2label

Read or replace the volume name of ext2, ext3, or ext4.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in all of its [12 test cases](../../userland/e2label/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
e2label IMAGE [NAME]
```

Without NAME, write the name and a newline. With it, store NAME in every copy of the superblock. An empty NAME clears the label. Only the first 16 bytes fit in the superblock. Longer names produce a warning. The image may be a file, a block device, or a device named as `LABEL=NAME` or `UUID=IDENTIFIER`. On a terminal, control characters in the name are spelled out.

## Limits

A mounted disk gets the name too. When a disk that is not mounted has changes in its journal, they are first copied to their places. NAME is refused, and the image stays as it was, for a disk that is in use otherwise, for an image file that is mounted or behind a loop device in use, and for one with multiple mount protection (the mmp feature) or a feature that is not known. The reference changes all of these.

## Related

[tune2fs(8)](tune2fs.md)

[Manual page](../../userland/man/pages/man8/e2label.8) · [All commands](README.md)
