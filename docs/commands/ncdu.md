<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ncdu.1. Do not edit it by hand. -->

# ncdu

See what fills the disk, and delete it.

Compared with **ncdu 1.22**, the version in Debian 13, in 46 of its [58 test cases](../../userland/ncdu/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Keys](#keys) · [Signs](#signs) · [Deleting](#deleting) · [Files](#files) · [Export](#export) · [Environment](#environment) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

See what fills the disk of the system.

```sh
ncdu -x /
```

Leave out folders and files by name.

```sh
ncdu --exclude .git --exclude '*.o' ~/src
```

Read the disk of another machine, and look at it here.

```sh
ssh server ncdu -x -o - / | ncdu -f -
```

Keep an export, from [cron(8)](cron.md) for instance.

```sh
ncdu -0xeo - / | gzip > night.json.gz
```

Look at it later.

```sh
zcat night.json.gz | ncdu -f -
```

## Usage

```
ncdu [OPTION]... [FOLDER]
ncdu -f FILE [OPTION]...
```

Read FOLDER, or the current one, with all that is in it, and list it with the largest first. The arrow keys go into a folder and back, d deletes, ? shows the keys, and q leaves.

A size is the space on the disk, as [du(1)](du.md) counts it, or with a the length of the files. A file with several names counts once in each folder that has it, however many of its names are there.

With `-o` the result goes to a file, and with `-f` it comes from one. So a server can be read at night, and looked at in the morning on another machine.

## Options

Most options have an opposite, which counts when it comes later.

### What to do

- **`-h`**, **`--help`**\
  Print a summary of the options.

- **`-v`**, **`-V`**, **`--version`**\
  Print the version.

- **`-f FILE`**\
  Show the export in FILE, or from standard input with `-`.

- **`-o FILE`**\
  Write an export to FILE, or to standard output with `-`, and show no list. The export is written beside FILE, in a folder that has to allow it, and takes its name when it is whole. So FILE can be the one that `-f` reads, and it stays as it was when the export fails or is stopped. A pipe or a device is written straight.

- **`-e`**, **`--extended`**, **`--no-extended`**\
  Keep the owner, the permissions, and the time of the last change of each item too. The list and an export can have them only then.

- **`--ignore-config`**\
  Read none of the files with options.

### What to count

- **`-x`**, **`--one-file-system`**, **`--cross-file-system`**\
  Leave out folders on other file systems.

- **`--exclude PATTERN`**\
  Leave out files and folders that fit PATTERN, whose \*, ?, and \[...] are those of a shell. It can fit the whole path, or the end of it from any slash on. The option can be given more than once.

- **`-X FILE`**, **`--exclude-from FILE`**\
  Leave out what fits a line of FILE.

- **`--exclude-caches`**, **`--include-caches`**\
  Leave out what is in a folder with a CACHEDIR.TAG, which marks a cache.

- **`-L`**, **`--follow-symlinks`**, **`--no-follow-symlinks`**\
  Count the file that a symbolic link leads to in place of the link. A link to a folder stays a link.

- **`--exclude-kernfs`**, **`--include-kernfs`**\
  Leave out file systems that the kernel makes up, such as `/proc` and `/sys`. This is for Linux and Breenix.

### While it reads

- **`-0`**, **`-1`**, **`-2`**\
  Show nothing, one line, or a window. Without one of them, the list has a window, an export to a file a line, and one to standard output nothing. With `-0` or `-1` the list takes the terminal only when all is read. That is good for a slow one. The window of an export is on the terminal, also when standard output goes to a file.

- **`-q`**, **`--slow-ui-updates`**, **`--fast-ui-updates`**\
  Show it every two seconds and not ten times a second.

### What the list allows

- **`-r`**\
  Turn off deleting. A second `-r` turns off the shell too.

- **`--enable-shell`**, **`--disable-shell`**\
  Have the key b, or not. It is on, except for an export.

- **`--enable-delete`**, **`--disable-delete`**\
  Have the key d, or not. It is on, except for an export, where it is always off.

- **`--enable-refresh`**, **`--disable-refresh`**\
  Have the key r, or not. It is on, except for an export, where it is always off.

- **`--confirm-quit`**, **`--no-confirm-quit`**\
  Ask before q leaves, or not, as it is without the option.

- **`--confirm-delete`**, **`--no-confirm-delete`**\
  Ask before d deletes, as it is without the option, or not.

### What the list shows

Most of these are only the start: a key changes them.

- **`--si`**, **`--no-si`**\
  Count in units of 1000 bytes, and not of 1024.

- **`--apparent-size`**, **`--disk-usage`**\
  Show the length of files, or the space on the disk, as it is without the option.

- **`--hide-hidden`**, **`--show-hidden`**\
  Hide what starts with a dot or ends with a tilde, and what a pattern leaves out.

- **`--show-itemcount`**, **`--hide-itemcount`**\
  Show how many items each folder has.

- **`--show-mtime`**, **`--hide-mtime`**\
  Show the time of the last change, for which `-e` has to be there.

- **`--show-graph`**, **`--hide-graph`**\
  Show a bar for each size, as it is without the option, or none.

- **`--show-percent`**, **`--hide-percent`**\
  Show the share of the folder that is open.

- **`--graph-style STYLE`**\
  Draw bars with hash, which are # signs, or in finer steps with half-block or eighth-block.

- **`--sort COLUMN`**\
  Sort by disk-usage, name, apparent-size, itemcount, or mtime. With `-asc` or `-desc` behind it, such as name-desc, the smallest or the largest comes first.

- **`--enable-natsort`**, **`--disable-natsort`**\
  Compare numbers in names as numbers, so that file9 comes before file10, or not.

- **`--group-directories-first`**, **`--no-group-directories-first`**\
  Have folders before files.

- **`--color SCHEME`**\
  Use no colors with off, as it is without the option, or those of dark or dark-bg. dark-bg has a black background of its own.

## Limits

An export cannot be read again with r. The binary form of version 2 is refused, and so are its options, such as `-O` and `-t`. On macOS a scan of / counts what a firmlink shows twice, and `--exclude-firmlinks` is refused. Numbers are grouped with periods in every language. A terminal has to have 60 columns and 17 rows, or ncdu shows only how to go on, and `TERM=dumb` is refused.

## Keys

- **`Up`**, **`Down`**, **`k`**, **`j`**, **`PgUp`**, **`PgDn`**, **`Home`**, **`End`**\
  Choose a line.

- **`Right`**, **`l`**, **`Enter`**\
  Go into the folder. On the line with /.., go back.

- **`Left`**, **`h`**, **`<`**\
  Go back to the folder above. The one that was scanned is the top.

- **`n`**, **`s`**, **`C`**, **`M`**\
  Sort by name, size, items, or the last change. The same key again turns the order round.

- **`t`**\
  Have folders before files, or not.

- **`a`**\
  Change between the space on the disk and the length of files. The last row has a star before the one that is shown.

- **`e`**\
  Hide or show what `--hide-hidden` names.

- **`g`**\
  Change between a bar, a percentage, both, and none.

- **`c`**, **`m`**\
  Show the number of items, or the last change.

- **`i`**\
  Show all about the item, and with 2 the other names of a file that has several.

- **`r`**\
  Read the open folder again. What the options left out stays out.

- **`b`**\
  Run a shell in the open folder. What it changes shows after r.

- **`d`**\
  Delete the item, after a question.

- **`?`**\
  Show the keys, and what the signs before a size mean.

- **`q`**\
  Close a window, stop a scan, or leave.

## Signs

A sign before the size tells more about an item.

- **`!`**, **`.`**\
  The folder could not be read whole, or one below it could not. Its size is too small then. The first row says \[incomplete] when it is the open folder.

- **`<`**\
  A pattern or a cache tag leaves it out.

- **`>`**, **`^`**\
  It is on another file system, or on one that the kernel makes up, and was left out.

- **`@`**\
  It is neither a file nor a folder, but a link or a device, for instance.

- **`H`**\
  It is a file with several names, and another line has counted it before.

- **`e`**\
  It is an empty folder.

## Deleting

d asks first. Of its answers, "don't ask me again" says yes, and counts until ncdu ends. When something cannot be deleted, a window shows why, and asks whether to stop, go on, or go on without more questions. Then what is left is read again, so the list shows what is on the disk.

ncdu deletes what the list shows, and nothing else:

- **`Links`**\
  A symbolic link is deleted, and never what it leads to.

- **`Other folders`**\
  Each folder has to be the very one that was read, at the path that the list shows, from the top down. If somebody has moved it, or put a link or another folder in its place, it stays, and all that is in it. ncdu looks at the whole path before it starts, after each question, and every twentieth of a second in between.

- **`New files`**\
  A file that came after the scan stays, and so does its folder.

- **`What was left out`**\
  What an option left out stays, and so do the folders around it. On its own line, a file that was left out can be deleted, and so can a cache or another file system if it is empty. A folder that a pattern left out cannot.

- **`An export`**\
  Nothing can be deleted from it, because the disk can be another one by now.

A file is known by its name. If another file has taken it since the scan, that one is deleted. A folder is known by its number on the disk, and a new folder can get the number of one that somebody has deleted.

## Files

- **`/etc/ncdu.conf`**, **`~/.config/ncdu/config`**\
  Options, one in a line, read in this order and before the command line. An argument follows a blank or a =, and \~/ at its start is the home folder. A line that starts with # is a comment. A line with a mistake ends ncdu, or after an @ is passed over as a whole. `-f`, `-o`, and a folder cannot be there.

## Export

An export is JSON: a list of the version of the form, 1 and 2, an object about the program that wrote it, and the folder. A folder is a list, with an object about itself first and then one for each file, or a list for each folder.

- **`name`**, **`asize`**, **`dsize`**\
  The name, for the top the whole path, the length in bytes, and the bytes on the disk. A size of 0 is left out.

- **`dev`**\
  The number of the file system, at the top, and where a folder has another one.

- **`ino`**, **`hlnkc`**, **`nlink`**\
  The number of a file with several names, true, and how many it has.

- **`notreg`**, **`read_error`**, **`excluded`**\
  True for what is neither a file nor a folder, true for what could not be read, and why it was left out: pattern, otherfs, or kernfs.

- **`uid`**, **`gid`**, **`mode`**, **`mtime`**\
  With `-e`, the owner, the group, the kind and the permissions, and the last change, in seconds since 1970.

What ncdu does not know in an export is passed over. ncdu of Debian reads these files, and ncdu reads those of Debian.

## Environment

- **`NCDU_SHELL`**, **`SHELL`**\
  What b runs, through `/bin/sh`. The first one that is set counts, and `/bin/sh` when there is none.

- **`NCDU_LEVEL`**\
  Set for that shell to how many ncdu there are above it.

- **`HOME`**, **`TERM`**, **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**, **`TZ`**\
  The home folder, the kind of terminal, whether it shows UTF-8, and the zone for times.

## Exit status

1 for a wrong option, a folder or an export that cannot be read, a terminal that ncdu cannot use, or an export that was stopped, and 0 otherwise. An export with something in it that could not be read is written, with a mark there, and the exit status is 1. For the list, a folder below the top that cannot be read is no failure.

## Notes

Names are bytes. Control characters, and bytes that are no text, are shown as signs such as `^G` and \~A, so they do nothing to the terminal.

A million files need about 60 MB of memory for the list. An export needs less than 10 MB, but it holds the names of the folder that it reads, and of those above it, which is about 50 MB for a million files in one folder.

The original, whose version is in the first row, leaves with 0 after some failures, and an export that is stopped or fails has taken the place of the old file. ncdu allows deleting from no export, also not with `--enable-delete`. When it cannot read a folder again, it says so and keeps the list. When it reads one again, a file that has got a second name counts once.

## Related

[du(1)](du.md), [df(1)](df.md), [find(1)](find.md), [rm(1)](rm.md), [tree(1)](tree.md), [htop(1)](htop.md)

[Manual page](../../userland/man/pages/man1/ncdu.1) · [All commands](README.md)
