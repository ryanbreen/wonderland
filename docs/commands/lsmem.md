<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lsmem.1. Do not edit it by hand. -->

# lsmem

List the ranges of memory blocks and whether each is online.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [58 test cases](../../userland/lsmem/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Columns](#columns) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

List the ranges of memory.

```sh
lsmem
```

List each block with its state and its zones.

```sh
lsmem -a -o BLOCK,STATE,ZONES
```

Print only the totals, in bytes.

```sh
lsmem --summary=only -b
```

## Usage

```
lsmem [options]
```

lsmem reads the memory blocks the kernel lists under `/sys/devices/system/memory`: the block size from `block_size_bytes`, and from each *memoryN* directory its *state*, *removable*, `valid_zones`, and the *nodeN* link that names its NUMA node. It prints a table of address ranges, merging neighboring blocks whose shown attributes agree, and then a summary of the block size and the memory online and offline.

A state of online or offline shows as itself, going-offline as on->off, and anything else as ?; all but online count as offline in the summary. The removable column is shown only for online blocks. Each zone word shows in its usual spelling (DMA, DMA32, Normal, Highmem, Movable, Device, or None), and a word that names no zone shows as Unknown.

Sizes are in units of 1024 with one decimal place, as in 1.5K or 128M, unless `-b` is given.

## Options

- **`-a`**, **`--all`**\
  List each block on its own rather than merging ranges. Not with `-S`.

- **`-b`**, **`--bytes`**\
  Print sizes in bytes.

- **`-J`**, **`--json`**\
  Print the table as JSON. Not with `-P`, `-r`, or `--summary=only`.

- **`-n`**, **`--noheadings`**\
  Leave out the header line.

- **`-o`**, **`--output list`**\
  Print the columns in the comma-separated *list*; a list that starts with + adds them to the default columns.

- **`--output-all`**\
  Print every column.

- **`-P`**, **`--pairs`**\
  Print each row as *NAME*=*"value"* pairs.

- **`-r`**, **`--raw`**\
  Print each row with its cells separated by single spaces.

- **`-S`**, **`--split list`**\
  Merge neighboring blocks only while the columns in *list* agree, or all of them with `none`. The columns that count are STATE, REMOVABLE, NODE, and ZONES; by default, those of them that are printed.

- **`-s`**, **`--sysroot dir`**\
  Read `dir/sys` rather than `/sys`.

- **`--summary[=when]`**\
  Print the summary `never`, `always` (the default when the option is not given), or `only` without the table (the meaning with no *when*). The summary follows only the table form.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Columns

- **`RANGE`**\
  The first and last addresses of the range.

- **`SIZE`**\
  The size of the range.

- **`STATE`**\
  The state of the range's blocks.

- **`REMOVABLE`**\
  Whether the kernel may take the memory offline.

- **`BLOCK`**\
  The block number, or the first and last numbers of the range.

- **`NODE`**\
  The NUMA node.

- **`ZONES`**\
  The zones the memory may join, separated by /.

The default columns are RANGE, SIZE, STATE, REMOVABLE, and BLOCK.

## Exit status

0 on success, and 1 when an argument is refused or the blocks cannot be read.

## Notes

A host without the directory reports that it cannot open it, and one whose directory lacks the block size reports that it does not support memory blocks. Breenix lists its memory blocks there.

## Related

[free(1)](free.md), [chmem(8)](chmem.md)

[Manual page](../../userland/man/pages/man1/lsmem.1) · [All commands](README.md)
