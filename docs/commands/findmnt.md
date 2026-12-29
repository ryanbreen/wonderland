<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/findmnt.1. Do not edit it by hand. -->

# findmnt

Query the mount tree.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [100 test cases](../../userland/findmnt/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Where to look](#where-to-look) · [Which ones](#which-ones) · [What to do with them](#what-to-do-with-them) · [What to show](#what-to-show) · [How to show it](#how-to-show-it) · [Exit status](#exit-status) · [Limits](#limits)

## Examples

Show which file system a directory is on.

```sh
findmnt -T /home
```

List only file systems on disks and servers.

```sh
findmnt --real
```

## Usage

```
findmnt [OPTIONS] [SOURCE | TARGET]
findmnt [OPTIONS] SOURCE TARGET
```

Display the mount tree or selected records.

An operand is a source, such as a device or `LABEL=home`, or a mount point. With two, both must match. A search shows a list, and everything else a tree when the columns include TARGET and the table has the numbers of the mounts.

Read `/proc/self/mountinfo`, falling back to `/proc/mounts` if absent. The fallback lacks mount IDs and propagation details.

## Where to look

- **`-k`**, **`--kernel[=mountinfo]`**\
  Read kernel mount records, which is the default.

- **`-m`**, **`--mtab`**\
  Read the same records, and show a list.

- **`-N`**, **`--task ID`**\
  Read the mounts that process ID sees.

- **`-s`**, **`--fstab`**\
  Read the filesystem configuration, `/etc/fstab`.

- **`-F`**, **`--tab-file FILE`**\
  Read a table from FILE, laid out like `/proc/self/mountinfo` or like fstab. Given more than once, read each one. FILE may be a pipe, such as `/dev/stdin`. With `-s`, FILE is laid out like fstab.

## Which ones

- **`-t`**, **`--types LIST`**\
  Include types, or exclude with a leading no.

- **`-O`**, **`--options LIST`**\
  Include mounts that have all the options in LIST. An option without its value matches any value. One with no in front must be absent, so that nosuid means without suid. Write +nosuid for the option nosuid itself.

- **`-S`**, **`--source NAME`**\
  Match the mount source: a device, a device number such as 8:2, a name, or LABEL=, UUID=, PARTLABEL=, or PARTUUID= and a value.

- **`-T`**, **`--target PATH`**\
  Find the filesystem containing PATH, with those that it covers there. In a table laid out like fstab, PATH must be the mount point.

- **`-M`**, **`--mountpoint DIR`**\
  Match a mount point exactly.

- **`--id NUMBER`**\
  Match the number of the mount.

- **`--real`**\
  Leave out the filesystems that keep nothing on a device or a server, such as proc, tmpfs, and overlay.

- **`--pseudo`**\
  Show only those.

- **`--shadowed`**\
  Show only mounts that another one on the same directory covers.

- **`-U`**, **`--uniq`**\
  Show only the last mount on each directory.

- **`-Q`**, **`--filter EXPR`**\
  Show the mounts for which an expression over the columns holds, such as FSTYPE == "xfs" && INO.USED > INO.AVAIL. It has the comparisons ==, !=, \<, \<=, >, and >=, the regular expressions =\~ and !\~, and !, &&, ||, and parentheses. Sizes are numbers with `-b` only, and percentages are text.

- **`-i`**, **`--invert`**\
  Show the mounts that do not match. With `-T`, only those on the path itself are left out. With `-D`, this shows the filesystems that it leaves out otherwise.

- **`-A`**, **`--all`**\
  Leave out no filesystem with `-D` or `-I`.

- **`-d`**, **`--direction forward|backward`**\
  Look from the first record or from the last one.

- **`-f`**, **`--first-only`**\
  Stop at the first match.

- **`-R`**, **`--submounts`**\
  Show everything mounted below the matches as well.

- **`-C`**, **`--nocanonicalize`**\
  Do not resolve links in the paths to look for, or in the mount points of a table that is not the kernel's.

## What to do with them

- **`-p`**, **`--poll[=LIST]`**\
  Wait, and show each change as it happens, with the column ACTION in front of the usual ones. LIST names the changes to show: mount, umount, remount, and move. OLD-TARGET is the mount point before a move or an unmount, and OLD-OPTIONS the options before a remount or an unmount. The columns for the size and the inodes are empty for an unmount. With `-f`, stop after one change.

- **`-w`**, **`--timeout MILLISECONDS`**\
  Stop waiting when nothing has changed for this long. A negative number stands for no limit.

- **`-x`**, **`--verify`**\
  Look for mistakes in `/etc/fstab`, or in the tables of `-F`. \[E] marks an error, and \[W] a warning: a mount point that is missing, given twice, or given before the directory that holds it, or that is a directory where the source of a bind mount is a file, or the other way around, a source that is missing or is no device, a file system that is not the one on the device or that the kernel does not list, and a root whose check does not come first. The search options and the operands choose the entries to check, and then entries are not compared with one another. The source of a type such as none is not checked, so a bind mount whose source is missing passes. With `-f`, only the first entry is checked, or with `-d backward` the last one.

- **`--verbose`**\
  With `--verify`, show what was found to be right as well.

## What to show

- **`-o`**, **`--output LIST`**\
  Choose the columns. Prefix the list with + to append columns to the defaults.

- **`--output-all`**\
  Show every column.

- **`-H`**, **`--list-columns`**\
  List the columns, and what each one shows.

- **`-D`**, **`--df`**\
  Show the columns of [df(1)](df.md), without the filesystems that hold no files of their own.

- **`-I`**, **`--dfi`**\
  Show the columns of `df -i` likewise.

- **`-b`**, **`--bytes`**\
  Show sizes in bytes.

- **`-c`**, **`--canonicalize`**\
  Resolve links in the sources shown. Mount points stay as the table has them.

- **`-e`**, **`--evaluate`**\
  Show the device for a source such as `LABEL=home`, or nothing if there is none.

- **`-v`**, **`--nofsroot`**\
  Leave out the directory in brackets that follows the source of a bind mount.

- **`--vfs-all`**\
  Show in VFS-OPTIONS every option of the mount, also those that have their usual value, such as suid and dev.

- **`-u`**, **`--notruncate`**\
  Never cut the options and the types where the terminal is too narrow for the table. The other columns are never cut: they get narrower, and a longer name runs on over the next column. Output that does not go to a terminal always has its full width.

## How to show it

- **`--tree`**\
  Draw a tree, also for a search and with `-l`.

- **`-l`**, **`--list`**\
  Omit tree branches.

- **`-a`**, **`--ascii`**\
  Draw branches in ASCII, as in every locale that is not UTF-8.

- **`-J`**, **`--json`**\
  Print JSON.

- **`-P`**, **`--pairs`**\
  Print `NAME="value"` pairs.

- **`-r`**, **`--raw`**\
  Escape field separators.

- **`-y`**, **`--shell`**\
  Use column names that a shell can take for variables, such as `MAJ_MIN`.

- **`-n`**, **`--noheadings`**\
  Omit the heading row.

- **`-h`**, **`--help`**\
  Show this guide.

- **`-V`**, **`--version`**\
  Show the version.

## Exit status

0 when something was found or a tree has nothing to show, and 1 when a search or a list found nothing or an error occurred. With `--verify`, 1 when there is an error or a line that does not parse, and with `--poll`, 0 when the time is up.

## Limits

`--kernel=listmount` of other versions is not supported. The column UNIQ-ID stays empty, as it does in the original without that option.

`--verify` differs from the original on purpose. A line that does not parse is counted, where the original ends with a segmentation fault. A type that is a list, such as ext4,xfs, matches each of its types. A bind mount of one file on another is no error, but one of a file on a directory, or of a directory on a file, is. With `-d backward -f`, the last entry is checked, where the original checks the first. Control characters in names are shown as \\xHH. A path with an equals sign is not taken for an unknown tag. Where a device holds nothing that is known, the reason is given as unknown, and not as an error of an earlier call. It cannot be used with `--filter`, which the original ignores there.

`--uniq` and `--verify` take each name in a table of the kernel as it is. Such a table can be a saved one, or that of a task in another mount namespace (`-N`), where a name leads elsewhere than here. The original looks for links in the names in the caller's own folders, and so can leave out a mount.

`--filter` compares two columns of inode counts as numbers. The original compares them as text, so that 900 is more than 1000. With `--poll`, the original shows the size and the inodes of the file system below for an unmount.

`--vfs-all` names only the propagation and bind options that are set. The original names their recursive forms with them, as in private,rprivate.

A column for `--poll` without that option is an error, and so is `--poll` with `--tree`.

`-m` does not add the options that only mount helpers know, from `/run/mount/utab`.

Labels and UUIDs come from the links in `/dev/disk`, or from the device itself when the caller may read it.

An input table of more than 256 MiB is refused.

On Breenix, FreeBSD, and macOS the kernel does not tell of changes, so `--poll` looks at the table once a second. A mount that comes and goes in between is not seen.

On macOS and FreeBSD the kernel table gives only SOURCE, TARGET, and FSTYPE, and on FreeBSD the OPTIONS that Linux has a word for. The rest is empty there, and a list takes the place of the tree.

[Manual page](../../userland/man/pages/man1/findmnt.1) · [All commands](README.md)
