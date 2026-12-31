<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/debugfs.8. Do not edit it by hand. -->

# debugfs

Inspect and edit ext2, ext3, and ext4 images.

Compared with **e2fsprogs 1.47.2**, the version in Debian 13, in 28 of its [33 test cases](../../userland/debugfs/suite).

> [!NOTE]
> **What's missing:** Volumes with encryption, case-insensitive names, and some other features, though `mke2fs` makes most of them. `e2fsck` refuses these, `debugfs` only reads them, and `resize2fs` can only make a mounted one larger, also one with quotas. [Limits](#limits) has more.

**On this page:** [Usage](#usage) · [Requests](#requests) · [Editing](#editing) · [Other options](#other-options) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Usage

```
debugfs [-cnw] [-b BYTES] [-z LOG] [-R REQUEST | -f FILE] IMAGE
```

Read requests from the terminal, from FILE with `-f` (a dash means standard input), or from one argument with `-R`. Double quotes group spaces in a request, and two of them inside a group stand for one. In a FILE, lines that begin with # are comments, and quit does not stop what follows it. Start in the root directory. A file can be named by path or by an inode number inside angle brackets. Numbers may be decimal, hexadecimal after 0x, or octal after 0.

## Requests

- **`ls [-cdlpr] [DIRECTORY]`**\
  List a directory. An entry shows its inode number, and its length in parentheses. `-l` shows modes, owners, sizes, and times. `-p` separates the fields with slashes. `-d` also shows names that were removed and not yet overwritten, between angle brackets. `-c` also shows the checksum of each block of the directory. A name in an encrypted directory shows only its length, and `-r` shows its bytes instead.

- **`cd DIRECTORY`**, **`pwd`**\
  Enter a directory, and show where the session is.

- **`stat FILE`**\
  Show an inode with its times, extended attributes, checksum, and device number, link target, blocks, or extents. An extent that was never written is marked with a u.

- **`blocks FILE`**\
  List the blocks a file uses, blocks of pointers included.

- **`bmap FILE NUMBER`**\
  Show where a block of a file is stored, counted from 0. A hole is 0, and a block that was never written is marked.

- **`imap FILE`**\
  Show where an inode is stored.

- **`icheck BLOCK...`**\
  Find the inodes that use blocks, for data, pointers, extents, or attributes.

- **`ncheck [-c] INODE...`**\
  Find the names of inodes. With `-c`, mark a name whose directory entry gives a type that the inode does not have.

- **`testb BLOCK [COUNT]`**, **`testi FILE`**\
  Tell whether blocks or an inode are marked in use.

- **`cat FILE`**, **`dump [-p] FILE DEST`**\
  Write a file to standard output, or copy it to a regular file. With `-p` the copy keeps its mode, owner, and times. When the owner cannot be changed, the copy does not keep its set-user-ID and set-group-ID bits.

- **`rdump SOURCE... DIRECTORY`**\
  Copy files, links, and directories with all they hold into a directory that exists. The copies keep their modes, owners, and times, without the set-user-ID, set-group-ID, and sticky bits. A copy replaces an older file of its name, and other names of that file keep what it held. Devices, pipes, and sockets are left out. A SOURCE that ends in a slash copies what it holds.

- **`stats [-h]`**\
  Show the superblock, and without `-h` the groups.

- **`lsdel [SECONDS]`**\
  List the deleted files whose blocks an image still names, the oldest first, or those of the last SECONDS. ext3 and ext4 forget the blocks when they delete a file, so few or none show there.

- **`logdump [-acsOS] [-n COUNT] [-b BLOCK] [-i FILE] [-f JOURNAL] [OUTPUT]`**\
  Show the transactions of the journal that are not in their places yet, to a file when OUTPUT is there. `-a` lists the blocks in each. `-b` shows the copies of one block, and `-i` those of the block with the inode of FILE, with that inode. `-c` shows the bytes of the copies. `-O` goes on to older transactions, or with `-n` until it saw COUNT of them. `-S` shows the superblock of the journal first. `-s` finds the journal by the copy of its inode in the superblock, and `-f` reads a file that holds a journal. OUTPUT cannot be the image or JOURNAL, also under another name. The original empties that file first. The lines about the blocks in an older transaction give the number that was expected there, as in the original, and the line before them says which one was found.

- **`htree_dump DIRECTORY`**\
  Show the index of a directory, and the names in each of its blocks. Each name has its hash before it, by which the index is in order.

- **`dx_hash [-v] [-h KIND] [-s SEED] NAME`**\
  Show the hash of a name. KIND is `half_md4` or tea, or a number: 1, 2, 4, or 5, where 4 and 5 take bytes above 127 as they are, and 1 and 2 take them for negative numbers. SEED is an ID as [tune2fs(8)](tune2fs.md) writes it. Without them, those of the volume count. `-v` shows both.

- **`help`**, **`quit`**\
  List the requests, or end the session.

The longer names of the original, such as `show_inode_info`, are accepted too.

## Editing

The image may be a file or a block device. `-w` refuses one that is mounted or in use, where the reference writes to it. Use `-z` LOG to save the original blocks to a new undo file for [e2undo(8)](e2undo.md). An empty LOG stands for debugfs-IMAGE.e2undo in the folder that `E2FSPROGS_UNDO_DIR` names, or else in `/var/lib/e2fsprogs`. Edits are staged until exit, and the contents of new files wait in blocks that were free. Requests that follow an edit in the same session see it. A request that fails changes no file, directory, or count.

- **`write SOURCE FILE`**\
  Copy a file of the system into the image. Holes stay holes.

- **`mkdir DIRECTORY`**, **`rmdir DIRECTORY`**\
  Make a directory, or remove an empty one.

- **`symlink FILE TARGET`**, **`mknod FILE p`**, **`mknod FILE b|c MAJOR MINOR`**\
  Make a symbolic link, a pipe, or a device.

- **`rm FILE`**\
  Take a name away, and free the file with its last name.

- **`ln FILE NAME`**, **`unlink FILE`**\
  Give a file one more name, or take a name away. The count of links of the inode stays, so set it with `set_inode_field`.

- **`kill_file FILE`**\
  Free the inode and the blocks of a file, and leave its names.

- **`clri FILE`**\
  Fill an inode with zeros. Its blocks stay marked as used.

- **`undel INODE [FILE]`**\
  Mark a deleted inode and its blocks as used again, and give it a name. lsdel shows which can come back. Without FILE it gets no name.

- **`set_inode_field FILE FIELD VALUE (sif)`**\
  Set a field of an inode. A time is a date as YYYYMMDDHHMMSS in UTC, whose end may be missing, now, or the seconds since 1970 after an @.

- **`set_super_value FIELD VALUE (ssv)`**\
  Set `volume_name`, `last_mounted`, `mnt_count`, or `max_mnt_count`.

With `-l` in place of the operands, the last two list their fields. A value that does not fit its field is refused, and so is a date that does not exist.

ln, unlink, `kill_file`, clri, and the last two bypass consistency checks. Keep an independent backup, and run e2fsck afterward.

No edit is possible while the journal holds changes that are not in their places yet, when a group descriptor is damaged, or on an image with a feature that [e2fsck(8)](e2fsck.md) does not know, such as encryption, bigalloc, or `inline_data`. The files that quota keeps are not changed with the others, so a disk that has them is marked for a check, which writes them again. When an image was not closed cleanly, its bitmaps may be wrong, and requests that need free blocks or inodes are refused. Run e2fsck first.

## Other options

Use `-b` to check the block size. `-c` opens the image without its bitmaps, which may be damaged, and prohibits writes, also together with `-w`, where the original goes on to write. `-n` reads on where a metadata checksum is wrong. An image whose superblock has a wrong checksum is opened that way by itself, with a warning. Use `-V` to display version information.

## Exit status

1 when the image cannot be opened, where the original reports the failure and returns 0. Otherwise the number of requests given with `-R` or `-f` that do not exist, and 0 when there are none. A request that fails does not change the status.

## Limits

A journal is not replayed, so files show without what it still holds, as with the original. Encrypted files show the bytes that are stored. The requests of the original that are missing are refused by name:

Changing files and directories: `expand_dir`, `copy_inode`, `modify_inode`, fallocate, and punch.

Changing metadata: freei, seti, freeb, setb, `zap_block`, `set_block_group`, features, dirty, `set_current_time`, `set_mmp_value`, and `init_filesys`.

Showing: `dump_extents`, filefrag, freefrag, `find_free_block`, `find_free_inode`, dirsearch, `inode_dump`, `block_dump`, `dump_unused`, `dump_mmp`, `list_quota`, `get_quota`, `orphan_inodes`, `supported_features`, and `show_debugfs_params`.

Extended attributes (`ea_list`, `ea_get`, `ea_set`, and `ea_rm`), journals (`journal_open`, `journal_write`, `journal_run`, and `journal_close`), extents (`extent_open`), and the session itself: open, close, chroot, and lcd.

dump reads the whole file before it writes, and leaves an older DEST as it was when the map of the blocks of FILE is damaged. The original empties DEST, and writes what it can.

rdump runs with the rights of its user over names that the image chose. It refuses a name that holds a slash, a link that is already where a file should go, a directory that the same SOURCE led to before, a second file of the same name, and a link target longer than a block. The original follows such a link, and writes into an older file, which changes it under all its names. Its copies of links do not keep their owners and times. DIRECTORY itself keeps its mode and times.

A small file that is stored inside its inode has its own length in cat, dump, and rdump. The original fills it with zeros up to 60 bytes. The copy of a file from before 1970 keeps its time.

When the attribute with the rest of a file inside its inode is missing, that is an error, where the original leaves the rest out. stat shows no attributes when they are damaged, as the original does. Extents that overlap, a block of pointers that is used twice, and a file with more data than the image has room for are errors.

icheck also finds inodes that hold a time of removal while they are in use. icheck and ncheck name the inodes and groups that are damaged, and go on behind them, where the original can stop without an answer. A bitmap or a table of inodes that lies outside its group is an error, unless the file system has `flex_bg`. The original takes a group with such a bitmap for empty, and reads inodes from such a table. `-c` does not open an image whose superblock is corrupt. The original does.

On a terminal, control characters in names, link targets, and labels are spelled out, also in error messages.

The hash legacy is published nowhere, so that `dx_hash` refuses it, and `htree_dump` leaves it out. `dx_hash` does not fold capitals (`-c` and `-e`). An index that leads to a block twice is an error. logdump `-i` shows no list of blocks for a file with extents.

Where a request of the original fails halfway, it can leave inodes and blocks that nothing uses, or a file that is cut off. Here it changes nothing. rm, `kill_file`, undel, and write do not touch the inodes of the file system itself. undel refuses an inode that is not deleted, and one with a block that another file has taken since. rmdir refuses the directory of the session. A name cannot be empty, hold a slash, or be in a directory twice. A new name in a directory with an index drops the index, and [e2fsck(1)](e2fsck.md) makes a new one.

`set_super_value` lacks the other fields of the original, and `set_inode_field` lacks checksum, which is always right by itself, author, and bmap. The options `-s`, `-i`, `-d`, and `-D` are refused. bmap does not change a mapping, and has no `-a`.

## Related

[e2undo(8)](e2undo.md), [dumpe2fs(8)](dumpe2fs.md)

[Manual page](../../userland/man/pages/man8/debugfs.8) · [All commands](README.md)
