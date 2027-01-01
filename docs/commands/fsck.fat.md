<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/fsck.fat.8. Do not edit it by hand. -->

# fsck.fat

Check and repair a FAT file system.

Compared with **dosfstools 4.2**, the version in Debian 13, in all of its [37 test cases](../../userland/fsck-fat/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Usage

```
fsck.fat [OPTIONS] DEVICE
```

Look for damage in the FAT12, FAT16, or FAT32 file system in a block device or an image file, and repair it. Without an option that says otherwise, it asks what to do about each fault, and at the end whether to write the changes. Nothing is written before that, except with `-w`.

These faults are repaired:

- A FAT32 backup boot sector or information sector that is missing or damaged, a count of free clusters that is wrong, and the mark of a volume that was not unmounted. A backup boot sector that only differs is left as it is with `-a`, like by the reference.
- Copies of the FAT that differ. Where the boot sector of FAT32 says that only one is in use, that one is taken, and the other gets its contents.
- Chains of clusters that leave the volume, loop, are shared, run through free or bad clusters, or do not fit the size of their file.
- Clusters that no file names. They become files FSCKnnnn.REC in the root directory with `-a`, `-f`, `-p`, and `-y`, and free ones otherwise.
- Names that are not valid or that two files have, long names whose parts do not fit together or do not belong to the file behind them, and wrong . and .. entries.
- Directories with a size, and directories whose clusters hold no entries.
- Labels that are not valid, or that differ between the boot sector and the root directory.

## Options

- **`-a`**\
  Repair without questions, in the way that is safest

- **`-A`**\
  Expect the Atari variant, or the standard one if `--variant=atari` was given before

- **`-b`**\
  Look at the boot sector only, and change nothing

- **`-c N`**\
  DOS code page of the short names (850). [mkfs.fat(1)](mkfs.fat.md) lists the pages

- **`-d PATH`**\
  Drop the file with this short name, or the first one if two have it. May be repeated

- **`-f`**\
  Keep lost clusters as files, rather than free them

- **`-F NUMBER`**\
  Use this copy of the FAT, 1 or 2. The other gets its contents

- **`-l`**\
  List the files that are checked

- **`-n`**\
  Change nothing, and ask nothing. The status says whether there is something to repair

- **`-p`**, **`-y`**\
  Same as `-a`

- **`-r`**\
  Ask before a repair, which is the default

- **`-S`**\
  Take a space inside a short name for damage

- **`-t`**\
  Read every cluster, and mark those that cannot be read as bad

- **`-u PATH`**\
  Undelete the file with this short name, whose first letter is lost. May be repeated. It gets clusters from its first one on, as far as they are free

- **`-U`**\
  Allow only uppercase letters in the label

- **`-v`**\
  Say more

- **`-V`**\
  Check again after the repair

- **`--variant=TYPE`**\
  Variant of the file system: standard or atari, or atari12 or atari16 to say how many bits an entry of the FAT has

- **`-w`**\
  Write each repair at once

- **`--help`**\
  Show a short guide

- **`--version`**\
  Show the version

At a question, q quits. If nothing was written yet, the volume stays as it was.

## Exit status

- **`0`**\
  Nothing is wrong, or only what `-a` leaves as it is: a backup boot sector that differs, and a long name that does not belong to its file

- **`1`**\
  Something was wrong, whether it was repaired or not, or the check could not go on. If something had to stay, such as clusters that two files share, or a directory with more than 65536 entries, the volume also keeps its mark of one that was not unmounted

- **`2`**\
  The options were not right

- **`6`**\
  The device cannot be opened, or it is in use. An image file that was mounted while the check ran is not written either

## Repairs

A repair keeps text that can still be read, where the reference loses some of it. Its other questions, answers, and lines are the reference's. These differ:

- Two files that share clusters each get their own copy. The question has this as one more answer. Where there is no room for a copy, they stay shared, a line says so, and the status is 1 until a check finds room. Of two directories that share clusters, the second is cut.
- Before an entry, a label, or an end mark is written, the FAT has to say that the cluster belongs to that directory alone. Where a file or another directory has it too, the directory gets its own copy of the entries in it, or leaves the cluster if it has none there. If neither can be done, a line says so, nothing is written there, and the status is 1. A file that has too few clusters in one FAT counts with those of the other.
- The end of a chain behind the size of its file becomes a file FSCKnnnn.REC. Where files got shorter, lost clusters are kept in this way also without `-a` and `-f`.
- A free cluster at the end of a chain stays as the last one of the file. An unreadable one (`-t`) is replaced by an empty one, so that what follows keeps its place.
- A cluster that is marked as bad keeps the mark. Its text is copied to a good one. Without room for that, or for an empty one in place of an unreadable one, it stays where it is, and the status is 1. A mark that only the FAT not chosen has is kept where the other says that the cluster is free. Where that one has it in a file, the mark goes, as with the reference.
- Where the copies of the FAT differ, `-a` takes the one with fewer faults, and links and text that only the other one has are used too.
- A directory whose clusters hold no entries becomes a file. Single clusters without entries are taken out of a directory, and kept as files.
- A file whose name is replaced keeps its long name. Of two files with the same short and long names, the renamed one loses the long name.
- An entry in the place of . or .. moves with its long name, and the directory grows if it has no room.
- A label mark on a file with text is taken away, and so is a mark on the . or .. entry or a reserved bit that keeps the kernel or the reference from reading a directory.
- A backup of the boot sector that is none is not used, and neither is one with another layout if no FAT begins where it says. If one begins where the original says, too, a second question comes before the backup takes its place. Without room between the boot sector and the FAT, no backup or information sector is written elsewhere.
- Where the sizes in the boot sector cannot be right, and the backup of a FAT32 volume is whole, a question offers to put the backup in its place, and the check goes on with it. Where there are backups that differ, as an older volume can leave one, each is shown with its sector, its size, and its label, and the one that fits the FATs and the root directory comes first. With `-a` and `-n` the boot sector stays, and the check ends with the error.
- A volume without the label field of DOS 4 gets none.
- The answer that sets a new label in place of one with lowercase letters asks for it. The reference's does nothing.

## Limits

A device that is mounted or in use is checked with `-n` and `-b`, and is not repaired. The reference repairs it while the kernel writes to it.

`-n` changes nothing, also together with `-a`. Control characters in names, and a slash in a long one, are shown as \\ooo, and characters that are not seen or that change the direction of the text as \\uxxxx.

Lost clusters become files, also those of a directory whose entry is gone. In a full root directory of FAT12 or FAT16, those that find no place stay as they are, and a line says how many. Where the first sectors of both copies of the FAT are damaged, `-F` chooses one.

A FAT32 volume whose boot sector has a number of entries for a root directory in front of the clusters is refused, because the clusters may not be where they seem to be. The reference goes on, and its repairs can be written over files.

The FAT of an Atari floppy disk has entries of 12 bits, and that of a larger volume has 16, but not always. Where both fit, the files say which: if there is nothing wrong with the other width, it is taken, and if there is much more wrong, and no file of two clusters or more is whole with that other width, the usual one is taken. In between, the check ends with an error and writes nothing, and `--variant=atari12`, `--variant=atari16`, or `-F` has to say it.

Where a full volume has an unreadable directory cluster (`-t`) whose directory cannot be changed either, because files share its clusters, the check ends with an error.

Volumes with more than two copies of the FAT, with no reserved sector, or with clusters whose size is no power of two are refused.

## Related

[fatlabel(8)](fatlabel.md), [mkfs.fat(1)](mkfs.fat.md)

[Manual page](../../userland/man/pages/man8/fsck.fat.8) · [All commands](README.md)
