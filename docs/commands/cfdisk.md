<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/cfdisk.8. Do not edit it by hand. -->

# cfdisk

Inspect disk layouts and edit partition tables in images.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 8 of its [12 test cases](../../userland/cfdisk/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
cfdisk [-rz] [-L[WHEN]] [--lock[=MODE]] [-b SIZE] [IMAGE]
```

Open the selected disk or image and list its partitions and free space in sector order. The default path is `/dev/sda`. Changes can be saved to an image file, and to a block device that is not in use: one that is opens for reading alone.

On a disk without a table, choose gpt, dos, sgi, or sun for a new one, or load for a script of [sfdisk(8)](sfdisk.md). A new sgi or sun one has the partitions that such a disk has by custom, as the one for all of the disk. The signature of a file system, swap area, or RAID member that is already on the disk is named there. Saving a new label can destroy what was on the disk. Use [wipefs(8)](wipefs.md) to remove a signature. Changes stay in memory until you request a write with uppercase W and confirm by typing yes and Enter. Quitting discards outstanding edits. Saving can destroy data. Changing a partition boundary does not resize its file system.

## Options

- **`-r`**, **`--read-only`**\
  Open for reading alone.

- **`-z`**, **`--zero`**\
  Begin with an empty layout. The old disk label remains intact until a confirmed write.

- **`-L`**, **`--color[=WHEN]`**\
  Highlight the current row. Choose always, never, or auto. The default auto setting honors `NO_COLOR`.

- **`--lock[=MODE]`**\
  Use an exclusive lock. Set MODE to yes or 1 to wait, which is also the default, nonblock to fail on contention, or no or 0 to proceed without a lock. The option overrides `LOCK_BLOCK_DEVICE`. Without either setting, no lock is taken.

- **`-b`**, **`--sector-size SIZE`**\
  Take sectors of 512, 1024, 2048, or 4096 bytes, whatever the disk says. This is for the image of a disk with larger sectors, as a file does not tell them.

- **`-h`**, **`--help`**\
  Show command syntax and exit.

- **`-V`**, **`--version`**\
  Print the compatible util-linux release banner and exit.

## Keys

Use the up and down arrows to select a row. The left and right arrows select a menu entry, and the menu has the ones that fit the row. Enter runs it. Escape cancels a prompt.

The kind of a new table and the type of a partition come from a list: go through it with the arrows, Page Up, and Page Down, or type the first letter of a line, and take one with Enter.

Use n on a free row to add a partition, r to resize one, or d to delete one. Enter a size in bytes or append a binary suffix such as K, MiB, or G. Sizes round up to a sector. An empty response accepts the displayed size. Use t to set the partition type, b to toggle the DOS boot flag, or to choose the partition that an SGI computer starts from, and s to number entries in start order.

Use x for details, h for a page with all keys, u to export the staged layout to a new sfdisk script, W to save, and q to exit.

When standard input is not a terminal, the same keys are read from it, each answer ends with a new line, a label and a type are typed as such, nothing is drawn, and the first error ends the program.

## Limits

Supported labels are GPT, of which a new one has 128 entries, DOS, SGI, and Sun. A disk with a BSD label can be edited, and [fdisk(1)](fdisk.md) makes one. A new partition starts behind the label and the code to start from that belongs to it. What u writes has the lines that [sfdisk(8)](sfdisk.md) needs to make a Sun, SGI, or BSD label the same again. A partition on a free row inside an extended one is a logical one, and one on another row is a primary one. The extended partition can't become smaller than its logical ones need. A DOS table whose boot record for a logical partition is damaged is refused by every command that edits. So is a DOS table that hides a GPT, as a damaged protective one does, and the table of a disk that ends before its GPT does. Use `-z` to begin with a new table.

## Where it works

macOS and FreeBSD have no `/dev/sda`, so FILE must be given there. cfdisk edits the image file of a disk on them, and no device.

## Related

[fdisk(8)](fdisk.md), [sfdisk(8)](sfdisk.md)

[Manual page](../../userland/man/pages/man8/cfdisk.8) · [All commands](README.md)
