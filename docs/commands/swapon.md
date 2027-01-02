<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/swapon.8. Do not edit it by hand. -->

# swapon

Start swapping to devices and files, or list the areas in use.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [22 test cases](../../userland/swapon/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Files](#files) · [Notes](#notes) · [Related](#related)

## Examples

Prepare a swap file, and use it with a priority.

```sh
mkswap /var/swap
swapon -p 5 /var/swap
```

List what is in use.

```sh
swapon --show
```

## Usage

```
swapon [options] area...
swapon -a [options]
swapon [-s|--show[=columns]]
```

Ask the kernel to use each *area*, a block device or a file that [mkswap(8)](mkswap.md) has prepared, for memory pages that it moves out of main memory. With no *area* and no `-a`, list the areas in use.

An *area* is a path, or a tag: `LABEL=`, `UUID=`, `PARTLABEL=`, or `PARTUUID=`.

Only the superuser may start swapping. Before it asks the kernel, swapon reads the area's header and checks it. It warns about an area that other users can read or write, or that root does not own. It refuses a file with holes.

## Options

- **`-a`**, **`--all`**\
  Use every entry of type swap in `/etc/fstab`. An entry with the option `noauto` is skipped, and so is an area that is in use. An entry with `nofail` is skipped if its area does not exist.

- **`-d`**, **`--discard[=policy]`**\
  Tell the device about pages that are not in use. `once` does so for the whole area at first, and `pages` for each group of pages as it is freed. Without a policy the kernel does both.

- **`-e`**, **`--ifexists`**\
  Skip areas that do not exist.

- **`-f`**, **`--fixpgsz`**\
  Run [mkswap(8)](mkswap.md) on an area that was made for another page size, and keep its label and UUID.

- **`-o`**, **`--options list`**\
  Use these fstab options, separated by commas: `pri=number`, `discard`\[=*policy*], and `nofail`.

- **`-p`**, **`--priority number`**\
  Fill the area before those with a lower number, from 0 to 32767. Areas with the same number share the pages.

- **`-T`**, **`--fstab path`**\
  Read this file, or the files of this directory whose names end in `.fstab`, and not `/etc/fstab`.

- **`-v`**, **`--verbose`**\
  Say what is done.

- **`-L label`**\
  Use the area with this label.

- **`-U uuid`**\
  Use the area with this UUID.

- **`-s`**, **`--summary`**\
  List the areas in the form of `/proc/swaps`. `--show` has replaced it.

- **`--show[=columns]`**\
  List the areas in a table. The columns are NAME, TYPE, SIZE, USED, PRIO, UUID, and LABEL. The first five are shown by default.

- **`--output-all`**\
  Show every column.

- **`--noheadings`**\
  Leave out the headings.

- **`--raw`**\
  Do not align the columns.

- **`--bytes`**\
  Show sizes in bytes.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 on success, 1 for a usage error, and 255 when an area could not be used.

## Files

`/etc/fstab`, `/proc/swaps`, `/dev/disk/by-label`, `/dev/disk/by-uuid`

## Notes

A kernel without swap support answers “`Function not implemented`”, which swapon reports for each area. FreeBSD's own swapon(8) and [swapoff(8)](swapoff.md) are for its areas: this swapon cannot use them.

## Related

[mkswap(8)](mkswap.md), [swaplabel(8)](swaplabel.md), [swapoff(8)](swapoff.md), swapon(2), fstab(5)

[Manual page](../../userland/man/pages/man8/swapon.8) · [All commands](README.md)
