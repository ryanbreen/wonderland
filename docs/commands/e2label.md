<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/e2label.8. Do not edit it by hand. -->

# e2label

Read or replace the volume name of ext2, ext3, or ext4.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in 11 of its [12 test cases](../../userland/e2label/suite).

> [!NOTE]
> **Limits:** NAME is refused, and the image stays as it was, for a disk that is mounted or in use, for one whose journal needs to be replayed, and for one with multiple mount protection (the mmp feature) or a feature that is not known. The reference changes the first, and replays the journal of the second.

## Usage

```
e2label IMAGE [NAME]
```

Without NAME, write the name and a newline. With it, store NAME in every copy of the superblock. An empty NAME clears the label. Only the first 16 bytes fit in the superblock. Longer names produce a warning. The image may be a file, a block device, or a device named as `LABEL=NAME` or `UUID=IDENTIFIER`. On a terminal, control characters in the name are spelled out.

## Related

[tune2fs(8)](tune2fs.md)

[Manual page](../../userland/man/pages/man8/e2label.8) · [All commands](README.md)
