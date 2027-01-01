<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/umount.1. Do not edit it by hand. -->

# umount

Detach mounted filesystems.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 16 of its [19 test cases](../../userland/umount/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own. Where it is installed set-user-ID all the same, it gives those rights up before anything else, and lends root's rights to nobody.

## Usage

```
umount [OPTIONS] TARGET... | -a [-t TYPES] [-O OPTIONS]
```

Detach what is mounted on each TARGET, which is a directory or a source. The source is a device, or LABEL=, UUID=, PARTLABEL=, or PARTUUID= with what names it. A disk image is the source if just one loop device shows it. Where mounts are stacked on a directory, the one on top goes.

## Options

- **`-l`**, **`--lazy`**\
  Detach now and release held resources later

- **`-f`**, **`--force`**\
  Ask the kernel to force removal

- **`-R`**, **`--recursive`**\
  Remove children before their parent

- **`-A`**, **`--all-targets`**\
  Remove every mount of the device that is mounted on TARGET. With `-R`, remove what is mounted below or on top of each one first.

- **`-a`**, **`--all`**\
  Process the mount table in reverse

- **`-t`**, **`--types LIST`**\
  With `-a`, detach only mounts of the comma-separated types, or with no in front, only the others. A TARGET is detached whatever its type, and `-R` does not go with this.

- **`-O`**, **`--test-opts LIST`**\
  With `-a`, detach only mounts that have all the options in LIST. One with no in front must be absent; write +noexec for the option noexec itself.

- **`-r`**, **`--read-only`**\
  Make a mount that is busy read-only instead of failing.

- **`-d`**, **`--detach-loop`**\
  Free the loop device of the mount as well. A device that mount attached frees itself without this. Where mounts are stacked, this is the device of the one that was detached. The device is known by its number: if its name leads to another one by now, that other one stays attached, which other versions detach.

- **`-N`**, **`--namespace NS`**\
  Work in the mount namespace of the process with ID NS, or in the one that the file NS names. Relative paths start from the root of that namespace.

- **`-i`**, **`--internal-only`**\
  Do not run a helper. See [Helpers](#helpers).

- **`-n`**, **`--no-mtab`**\
  Do not write `/etc/mtab`. This version never writes it.

- **`-q`**, **`--quiet`**\
  Omit missing mount diagnostics

- **`-v`**, **`--verbose`**\
  Report successful detachments. In this and in every other message, a control character in a name shows as a question mark

- **`-c`**, **`--no-canonicalize`**\
  Use literal target paths, and do not look at them first. A relative path is one below the current directory. A link goes to the kernel as it is, and with `-d` its loop device is then the one of the mount that is gone from the table, which other versions leave attached with a message.

- **`--fake`**\
  Resolve targets without detaching

- **`-h`**, **`--help`**\
  Show this guide

- **`-V`**, **`--version`**\
  Show the version

## Helpers

If `/sbin/umount.TYPE` exists for the type that the mount table gives, it runs in place of the system call, with the mount point, then `-n`, `-l`, `-f`, `-v`, and `-r` for each of those that was given, and `-N` with the path of the namespace that `-N` named. For a type such as fuse.sshfs without a helper of its own, umount.fuse runs, and gets the whole type after `-t`. The helper runs in umount's own namespace, or not at all if that one cannot be opened, and without the variables that [mount(1)](mount.md) names. With `-R` it always gets `-n`. A helper named by a uhelper option is not run, since only `/run/mount/utab` holds that name.

## Exit status

0 for success, 1 for wrong usage, and 2 when the namespace cannot be entered. Each mount that cannot be detached adds 32, and each TARGET that `-A` or `-R` does not find adds 1. A helper adds its own status, or 255 if a signal ended it, and 126 if it cannot run. The sum stops at 255. With `-a`, the status is 32 when any mount stays.

## Limits

The kernel finds a mount by its path. So `-A`, `-a`, and `-R`, which take their mounts from the table, detach what lies on top of a mount that another one covers, even when that is a mount of something else. A source whose directory has a later mount on it is refused. This is the same in other versions.

A mount whose server is gone can block whoever looks at it. With `-f`, `-l`, or `-c`, umount does not look at a target before the kernel is asked, if it is given by the absolute path that the mount table has. Any other target needs `-c` for that.

Without `/proc`, only directories can be detached, and not with `-A` or `-R`. So umount `-l` `/proc` `/sys` detaches both, where other versions leave the second.

`-r` leaves a busy mount as it is if the mount table does not have the path given. A mount that it makes read-only keeps its other options, such as nosuid and sync, which other versions drop.

A mount table of more than 256 MiB is refused.

## Where it works

On macOS and FreeBSD the mount table comes from the kernel's mount list. A plain detach uses unmount(2). `-l` fails there, and so does `-f` on macOS. On FreeBSD `-f` detaches a mount that is busy.

[Manual page](../../userland/man/pages/man1/umount.1) · [All commands](README.md)
