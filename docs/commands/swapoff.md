<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/swapoff.8. Do not edit it by hand. -->

# swapoff

Stop swapping to devices and files.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [8 test cases](../../userland/swapoff/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Files](#files) · [Notes](#notes) · [Related](#related)

## Examples

Stop using one swap file, and say so.

```sh
swapoff -v /var/swap
```

Stop using all of them.

```sh
swapoff -a
```

## Usage

```
swapoff [-v] area...
swapoff -a [-v]
```

Ask the kernel to stop using each *area* for swapping. The kernel first brings the area's pages back to main memory, which can take a while. It refuses if there is no room for them.

An *area* is a path, or a tag: `LABEL=`, `UUID=`, `PARTLABEL=`, or `PARTUUID=`. A tag also finds an area in use whose header holds it. Only the superuser may stop swapping.

## Options

- **`-a`**, **`--all`**\
  Stop swapping to every area that `/proc/swaps` lists, and to those of the swap entries in `/etc/fstab`. An entry whose area is not in use is no error.

- **`-v`**, **`--verbose`**\
  Say what is done.

- **`-L label`**\
  Stop swapping to the area with this label.

- **`-U uuid`**\
  Stop swapping to the area with this UUID.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

- **`0`**\
  Success.

- **`2`**\
  There was not enough memory for the pages.

- **`4`**\
  An area could not be stopped for another reason.

- **`16`**\
  A usage error, or a caller who is not the superuser.

- **`32`**\
  Every area of `-a` failed.

- **`64`**\
  Some of the areas of `-a` failed.

- **`255`**\
  A tag names no area.

With more than one *area*, or with areas and `-a`, the status is the bitwise OR of the status of each. For example, 6 means that there was not enough memory for one area, and that another could not be stopped for another reason. Test for 255 first, since it holds every bit. The areas of `-a` count together, as 32 or 64. A caller who is not the superuser gets 16 at the first refusal, whatever came before it.

## Files

`/etc/fstab`, `/proc/swaps`, `/dev/disk/by-label`, `/dev/disk/by-uuid`

## Notes

A kernel without swap support answers “`Function not implemented`”, which swapoff reports for each area. FreeBSD's own [swapon(8)](swapon.md) and swapoff(8) are for its areas: this swapoff cannot use them.

## Related

[mkswap(8)](mkswap.md), [swapon(8)](swapon.md), swapoff(2), fstab(5)

[Manual page](../../userland/man/pages/man8/swapoff.8) · [All commands](README.md)
