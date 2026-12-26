<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/fstrim.8. Do not edit it by hand. -->

# fstrim

Discard a mounted filesystem's unused blocks.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [19 test cases](../../userland/fstrim/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
fstrim [OPTION] ... DIRECTORY
fstrim [OPTION] ... -a | -A | -I FILES
```

Ask the filesystem mounted at DIRECTORY to discard the blocks it is not using, with FITRIM. The filesystem decides which blocks; nothing in use is touched. With `-a`, `-A`, or `-I`, trim each listed filesystem that is mounted read-write from a device, and pass over the ones that cannot discard.

`-A` and `-I` trim a table entry only when its device is the one mounted at its target: the same device node by device number, or the source `/proc/self/mountinfo` lists, once the target is open, for the mount there with the open directory's device number. A source name alone never counts, so a disk mounted over the target after the tables were read is passed over, and without mountinfo only the device node can match. An entry that names another device, such as a stale line left after a disk was replaced, is passed over in silence; util-linux's fstrim trims whatever is mounted at the target. A target that is there but cannot be opened, for want of rights for example, is reported and counts as a failure, where util-linux's fstrim says nothing and ends with 0. A UUID=, LABEL=, PARTUUID=, or PARTLABEL= entry counts only where its `/dev/disk/by-*` link resolves it.

## Options

- **`-a`**, **`--all`**\
  Every mounted filesystem whose source is a device.

- **`-A`**, **`--fstab`**\
  The filesystems `/etc/fstab` names, and the root filesystem the kernel command line names when `/etc/fstab` leaves it out.

- **`-I`**, **`--listed-in FILES`**\
  The first of these colon-separated tables that has entries, and only the filesystems it lists. A filesystem that several entries name is trimmed once, by the first of them that can be: an entry that is read-only, not mounted, or of another type takes nothing from the others. The last filesystem goes first.

- **`-t`**, **`--types LIST`**\
  With `-a`, `-A`, or `-I`, only these filesystem types; a leading no excludes them instead.

- **`-o`**, **`--offset BYTES`**\
  Start this far into the filesystem. A number may be hexadecimal after 0x and end in K, M, G, KiB, KB, and so on.

- **`-l`**, **`--length BYTES`**\
  Search this many bytes for free blocks.

- **`-m`**, **`--minimum BYTES`**\
  Leave free runs shorter than this.

- **`-n`**, **`--dry-run`**\
  Do everything except the discard.

- **`-v`**, **`--verbose`**\
  Print how many bytes were discarded.

- **`--quiet-unsupported`**\
  Say nothing about a filesystem that cannot discard.

## Exit status

0 on success, 1 on failure. With `-a`, `-A`, or `-I`: 32 when every filesystem failed, 64 when some did, and 0 when there was nothing to trim. Two exceptions follow util-linux's fstrim: with `-A` or `-I`, 32 when none of the tables could be read, and 255 when the first readable ones hold no entries at all (only blank and comment lines), so a script can tell an empty table from one whose filesystems needed no trimming.

## Where it works

Linux and Breenix serve FITRIM; Breenix needs root and reports its filesystems as unable to discard. macOS and FreeBSD have no FITRIM, so fstrim reports the filesystem as unsupported.

## Related

[blkdiscard(8)](blkdiscard.md), fstab(5)

[Manual page](../../userland/man/pages/man8/fstrim.8) · [All commands](README.md)
