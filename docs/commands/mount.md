<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/mount.1. Do not edit it by hand. -->

# mount

List or attach filesystems.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 54 of its [57 test cases](../../userland/mount/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own. Where it is installed set-user-ID all the same, it gives those rights up before anything else, and lends root's rights to nobody.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Mount options](#mount-options) · [Helpers](#helpers) · [Loop devices](#loop-devices) · [Exit status](#exit-status) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Make a file system in memory, and its mount point too.

```sh
mount -m -t tmpfs -o size=64m tmpfs /mnt/scratch
```

Show a tree of mounts in a second place, which follows the changes of the first.

```sh
mount --rbind --make-rslave /srv /mnt/srv
```

Keep later mounts of this namespace from all others.

```sh
mount --make-rprivate /
```

Make a mounted file system read-only.

```sh
mount -o remount,ro /mnt
```

Look into the image of a disk.

```sh
mount -o loop,ro disk.img /mnt
```

Do the same where the file system starts 1 MiB into the image.

```sh
mount -o offset=1MiB disk.img /mnt
```

## Usage

```
mount [-l] [-t TYPE]
mount -a [-t TYPE] [-O OPTIONS]
mount [OPTION]... SOURCE | TARGET
mount [OPTION]... SOURCE TARGET
mount --make-shared | --make-slave | --make-private | --make-unbindable TARGET
```

With no operands, list mounted filesystems.

With a SOURCE and a TARGET, attach the source at the target. SOURCE is a device, LABEL=, UUID=, PARTLABEL=, PARTUUID=, or ID= with a value, a directory for a bind mount, a regular file that holds a filesystem (see [Loop devices](#loop-devices)), or a name of any kind for a filesystem such as tmpfs that has no device. Without a type, a SOURCE that does not exist is on an NFS server if it has a colon, as in HOST:DIR, and an SMB share if it looks like //HOST/SHARE, for which the type is cifs. A missing name in `/dev` is neither.

With one operand, look for the rest in `/etc/fstab`, first for a line with that mount point and then for one with that source. A name as it stands there counts before one that a link or a tag leads to. A type after `-t` then takes the place of that in the line, but a list of types or one with no in front does not count. For a remount, look at what is mounted too. An automatic pass skips noauto and swap entries, and names each line of the file that does not parse.

A bind mount keeps the nosuid, nodev, noexec, and ro of the mount that it shows, unless an option such as suid or rw says otherwise.

On Breenix, an smb mount and the default automatic pass over `/etc/shares` run `/sbin/smbfsd`, which exits with mount's status. A listing prefers `/proc/self/mountinfo` and falls back to `/proc/mounts`. `LIBMOUNT_MTAB` selects a mountinfo fixture for listings. A table of more than 256 MiB is refused. The daemon handshake is limited to 4096 bytes. The kernel of Breenix refuses strictatime, nosymfollow, and X-mount.idmap. It takes sync and dirsync only for a filesystem on a disk, and lazytime only for ext2, ext3, ext4, and FAT. A message there does not name the option that a filesystem refuses, because that kernel does not say which. An older Breenix refuses recursive and X-mount.subdir too, takes noatime and nodiratime only for ext2, ext3, ext4, and FAT, and does not spread what is mounted below a shared mount to its peers.

## Options

### What to attach

- **`-a`**, **`--all`**\
  Attach automatic entries from fstab. With `-o` remount, remount everything that is mounted instead, or what `-t` and `-O` leave of it.

- **`-F`**, **`--fork`**\
  With `-a`, attach the entries all at once. One that belongs below another may then come too early.

- **`-O`**, **`--test-opts LIST`**\
  With `-a`, take only entries that have all of these options. no before an option asks that it be absent.

- **`-t`**, **`--types LIST`**\
  Set the type or filter the table. With several types, each is tried in turn, and auto among them stands for what the device holds. Without a type, or with types after no, the device is asked what it holds. If it does not say, each type in `/etc/filesystems` is tried, or without that file each in `/proc/filesystems` that is not nodev. A \* line in the first stands for the second. A device with two signatures that contradict each other is refused instead.

- **`--source SOURCE`**, **`--target DIR`**\
  Say which operand is which.

- **`-L`**, **`--label LABEL`**\
  The same as `--source` `LABEL=LABEL`

- **`-U`**, **`--uuid UUID`**\
  The same as `--source` `UUID=UUID`

- **`--target-prefix DIR`**\
  Put every mount point below DIR, those of fstab included.

- **`-m`**, **`--mkdir[=MODE]`**\
  Make the mount point, and the directories above it, if it is missing. MODE is octal, and 755 without one. The option X-mount.mkdir\[=MODE] does the same.

- **`--onlyonce`**\
  Refuse to attach a source that is already mounted at the target.

### Operations

- **`-B`**, **`--bind`**\
  Attach an existing file or directory elsewhere

- **`-R`**, **`--rbind`**\
  The same, with everything that is mounted below it. Options such as ro apply to the top mount alone.

- **`-M`**, **`--move`**\
  Relocate a mount

- **`--make-shared`**, **`--make-slave`**, **`--make-private`**, **`--make-unbindable`**\
  Change how the mount at TARGET passes on what is mounted below it: to its peers and from them, only from them, neither, or neither and without the right to be bound elsewhere. Beside another operation, or as an option in `-o` (shared, slave, private, or unbindable), this follows the mount. See mount\_namespaces(7).

- **`--make-rshared`**, **`--make-rslave`**, **`--make-rprivate`**, **`--make-runbindable`**\
  The same for every mount below TARGET as well

### Options for the filesystem

- **`-o`**, **`--options LIST`**\
  Set comma-separated flags and filesystem options. The last of several about the same thing wins. See [Mount options](#mount-options).

- **`--map-users FROM:TO:COUNT`**, **`--map-groups FROM:TO:COUNT`**\
  Show other owners at the mount than the filesystem has, as X-mount.idmap does. Each can be given again for more of them. One of the two, given once, can name a user namespace instead, such as `/proc/PID/ns/user`.

- **`-r`**, **`--read-only`**, **`--ro`**\
  Request read-only access. This is `-o` ro, and the last one of `-r`, `-w`, and the ro and rw of `-o` counts

- **`-w`**, **`--rw`**, **`--read-write`**\
  Request writable access. Without this option, a source that takes no writes, or that is mounted read-only already, is mounted read-only with a warning. So is a disk with features that the system reads and does not write. Breenix writes an ext4 as mkfs.ext4 makes it, and one with `uninit_bg`, `meta_bg`, or `sparse_super2`. It only reads one with `fast_commit`, `inline_data`, `large_dir`, `ea_inode`, mmp, quota, project, verity, read-only, or `shared_blocks`, and one whose journal is on another disk. The warning names those that are known, and says how to get a disk that can be written. The kernel decides, so with `-w` such a disk is mounted, and unmounted again at once. A `rw` in fstab is no `-w`, so an entry with it is mounted so too.

- **`-T`**, **`--fstab FILE`**\
  Read this configuration instead. A directory stands for the files in it whose names end in `.fstab` and do not start with a dot, in the order of their versions. The option can be given again for more files. Anything else, such as a device or a pipe, is refused. `LIBMOUNT_FSTAB` names a file when the option does not.

- **`--options-mode HOW`**\
  Say how fstab's options and those given here combine. ignore leaves fstab's out, append puts them after, prepend puts them before (the default, so that those given here win), and replace uses fstab's alone. Of loop, offset, and sizelimit, the first of each wins instead.

- **`--options-source LIST`**\
  Look only in fstab, only in mtab (what is mounted), or in neither (disable).

- **`--options-source-force`**\
  Look in fstab even when both operands are given, and fail if it has no such entry. The first line that fits both counts, also if only a symbolic link leads to its device and a later line has the names as given. No link counts for a type such as tmpfs, overlay, nfs, cifs, fuse, or fuse.sshfs, but one does for most others after fuse, such as fuse.bindfs.

### Other options

- **`-l`**, **`--show-labels`**\
  Add the label of each filesystem to the list, in brackets

- **`-N`**, **`--namespace NS`**\
  Work in the mount namespace of a process ID, or in the one that a file names. Every path is then looked up there, and a helper runs in mount's own namespace, or not at all if that one cannot be opened.

- **`-i`**, **`--internal-only`**\
  Do not run a helper. See [Helpers](#helpers).

- **`-s`**\
  Have the helper let options pass that it does not know. Only a helper does something with this.

- **`-c`**, **`--no-canonicalize`**\
  Keep operand paths as given

- **`-f`**, **`--fake`**\
  Plan without changing the mount table

- **`-n`**, **`--no-mtab`**\
  Write no `/etc/mtab`, which mount does not do in any case

- **`-v`**, **`--verbose`**\
  Describe each action

- **`-h`**, **`--help`**\
  Show this guide

- **`-V`**, **`--version`**\
  Show the version

## Mount options

These are for any filesystem, in `-o` and in fstab. Every other word is passed to the filesystem, which refuses what it does not know. A value can have quotation marks around it to hold a comma.

- **`ro`**, **`rw`**\
  Allow no writes, or allow them. `ro=vfs` is for this mount alone and `ro=fs` for the filesystem alone.

- **`nosuid`**, **`nodev`**, **`noexec`**, **`nosymfollow`**\
  Ignore set-user-ID bits and file capabilities, device files, permission to run programs, or symbolic links. suid, dev, exec, and symfollow allow them again.

- **`noatime`**, **`relatime`**, **`strictatime`**, **`nodiratime`**\
  Record no time of access, record it when it matters (the default), record it always, or record none for directories. atime, norelatime, nostrictatime, and diratime undo them.

- **`sync`**, **`dirsync`**, **`lazytime`**, **`mand`**, **`iversion`**, **`silent`**\
  Set what the filesystem does with its writes, times, locks, and messages. async, nolazytime, nomand, noiversion, and loud undo them.

With =recursive, an option for the mount, which are ro and all in the two groups after it, is also for the mounts below, as in `--rbind` `-o` `ro=recursive`.

- **`bind`**, **`rbind`**, **`move`**, **`remount`**\
  The same as `--bind`, `--rbind`, and `--move`, or change what is mounted already

- **`user`**, **`users`**, **`owner`**, **`group`**\
  Let others mount the entry. Only root can mount with this version, so of these what counts is that user and users imply noexec, nosuid, and nodev, and the others nosuid and nodev, unless a later option says otherwise.

- **`auto`**, **`noauto`**, **`nofail`**, **`_netdev`**, **`defaults`**, **`comment=TEXT`**, **`x-NAME`**, **`X-NAME`**\
  Notes in fstab for `-a` and for other programs. Of the last two kinds, the following do something:

- **`X-mount.mkdir[=MODE]`**\
  The same as `--mkdir`

- **`X-mount.subdir=DIR`**\
  Mount this directory of a new filesystem in place of its root. The mount shows up as a whole. A bind mount, a move, and a remount ignore this, as in the original.

- **`X-mount.idmap=MAP...`**\
  Show other owners at the mount than the filesystem has. Each MAP is FROM:TO:COUNT after u:, g:, or b: for users, groups, or both, which is the default, and a space separates them. FROM is the number in the filesystem. An owner that no map covers shows as nobody. The path of a user namespace can stand in place of the maps. The kernel wants a map for users and one for groups, and a filesystem that can do it. A remount can set this on a mount that has none, but not while something is mounted below: the original then loses what is there. A mapping cannot be changed.

- **`X-mount.owner=USER`**, **`X-mount.group=GROUP`**, **`X-mount.mode=MODE`**\
  Change the root of what was mounted to this owner, group, or octal mode

- **`X-mount.auto-fstypes=LIST`**\
  Accept only these types, or after no only others, when the device is asked what it holds

- **`X-mount.noloop`**\
  Set up no loop device for a regular file

- **`X-mount.nocanonicalize[=source|target]`**\
  Take the source, the target, or both as they are given. A bind mount can then have a symbolic link as its source or its target.

### Remounts

A remount of a mount point given alone keeps the options that fstab has for it, or else those that it is mounted with. It keeps them whatever `-t` says, which counts only with `-a`. With `--source` alone it takes the first line of fstab that has the source, and otherwise the last such mount, so that name the mount point where several have the source none. With both a source and a target, nosuid, nodev, noexec, nosymfollow, and ro end if they are not given again. What the filesystem itself has, such as sync and size=, stays in either case until an option changes it. `ro=vfs` and `rw=vfs` leave the filesystem as it is in either case, where the original makes it writable with both operands. With bind, only the mount changes, and just by the options that are given.

## Helpers

If `/sbin/mount.TYPE` exists for the type that is given or found, it runs in place of the system call. Its arguments are the source, the target, then `-s`, `-f`, `-n`, and `-v` for each of those that was given, `-o` with the options, and `-N` with the path of the namespace that `-N` named. The options start with ro or rw. Those that only mount follows, such as noauto, loop, and X-mount.mkdir, are left out. For a type such as fuse.sshfs without a helper of its own, mount.fuse runs, and gets the whole type after `-t`. A bind mount and a move have no helper.

With X-mount.subdir or X-mount.idmap, the helper runs in a mount namespace of its own. What it mounted on the target there then goes to the target here, as the directory or with the mapping that the option asks for. If the helper fails, or the directory is not there, nothing is mounted. What it mounts anywhere else is lost. Neither option goes with `-N` or a remount where there is a helper, and Breenix refuses both for smb.

A helper does not get `BASH_ENV`, ENV, HOME, IFS, `KRB_CONF`, LIBPATH, MAIL, NLSPATH, PATH, SHELL, `SHLIB_PATH`, or any variable that starts with `LD_`.

## Loop devices

A regular file of more than 1024 bytes is attached to a loop device (loop(4)), and that device is mounted. The device detaches itself when the filesystem is unmounted. A file that cannot be opened for writing is mounted read-only without a warning, even with `-w`. These options do the same for a source of any size and for a device:

- **`loop[=DEVICE]`**\
  Use this loop device, or without a value an unused one. For a link to a device in `/dev`, the device's own name is mounted

- **`offset=NUM`**\
  Start NUM bytes into the file

- **`sizelimit=NUM`**\
  Use at most NUM bytes of the file

A number can have a suffix such as K, MiB, or GB. If a loop device shows the same part of the file already, that one is mounted, also when several mounts start at once. Of several that do, it is the one that is mounted somewhere, or the first if all were attached by hand. The reference always takes the first, which can mount a filesystem from two devices at once and corrupt it. If the mount table cannot be read to tell, mount refuses. If one shows another part that overlaps, or if DEVICE names one while another has the file, mount refuses, since two devices would write over each other's data. A list names the file in place of the device that mount set up. Filesystems without a device, bind mounts, moves, and remounts ignore the three options.

## Exit status

0 on success, 1 for a usage error, an option with a value that does not parse, or something that fstab does not have, 2 when the namespace cannot be entered, or when the filesystem was mounted but its owner or mode could not be changed, 32 when a mount failed, and 64 when `-a` did some and failed at others. The status of a helper is passed on, or 255 if a signal ended it, or 126 if it cannot run. With nofail, a source that does not exist is no failure, and counts as a mount that was done.

## Limits

Nothing is recorded in `/run/mount/utab`, so a list does not repeat options that the kernel does not know, such as loop and user, and [umount(1)](umount.md) does not find the uhelper option there. The verity options (verity.hashdevice and the others) go to the filesystem like any other word, and so are refused.

X-mount.subdir stays inside the filesystem: neither .. nor a symbolic link leads out of it. The original can follow one to a directory of the host, and mounts that. A list of options with a quotation mark that is not closed is refused, where the original takes it as it is. A kernel without open\_tree(2) and its companions, such as that of an older Breenix, or a value of more than 255 bytes, means mount(2), which cannot do subdir, idmap, or recursive, so those are refused then.

With several types, only those are tried. The original mounts what an image file holds even if the list does not name it.

A list and every message show a question mark for each control character in a name, an option, or a label, so that a name cannot change the terminal. The original does so for the mount point alone.

## Where it works

On macOS and FreeBSD a listing reads the kernel's mount list, without mount IDs. The options are those that Linux has a word for on FreeBSD, and none on macOS. Attaching a filesystem there fails with "Operation not supported" and status 32.

## Related

[findmnt(1)](findmnt.md), [umount(1)](umount.md), [losetup(8)](losetup.md), fstab(5), mount\_setattr(2), user\_namespaces(7)

[Manual page](../../userland/man/pages/man1/mount.1) · [All commands](README.md)
