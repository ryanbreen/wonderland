<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/fsfreeze.8. Do not edit it by hand. -->

# fsfreeze

Suspend or resume writes to a mounted filesystem.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [28 test cases](../../userland/fsfreeze/suite).

## Examples

Stop all writing to a file system, as before a snapshot.

```sh
fsfreeze -f /mnt/data
```

Let it go on.

```sh
fsfreeze -u /mnt/data
```

## Usage

```
fsfreeze -f|-u mountpoint
```

With `-f`, ask the kernel to freeze the filesystem mounted at *mountpoint*, a directory: writes in progress finish, the filesystem is flushed to its device, and new writers wait until it is unfrozen. A frozen filesystem is consistent on its device, so a snapshot of the device taken then needs no repair. With `-u`, unfreeze it.

The kernel decides who may freeze a filesystem (root) and which filesystems can be frozen, and fsfreeze reports its refusal. Freezing the filesystem that holds fsfreeze, or the shell that would run the thaw, can leave nothing able to run it.

## Options

- **`-f`**, **`--freeze`**\
  Freeze the filesystem. *mountpoint* must be the root of a mount: its parent, the `..` of the directory fsfreeze opened, is on another device, or it is `/`. A directory left where a volume is not mounted is refused, rather than freezing the filesystem that holds it (a Wonderland check; the thaw makes none).

- **`-u`**, **`--unfreeze`**\
  Unfreeze the filesystem.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 on success, and 1 when an argument is refused, the mount point cannot be opened, is not a directory, or for `-f` is not the root of a mount, or the kernel refuses the request.

## Notes

Linux and Breenix answer a freeze of a frozen filesystem with EBUSY and a thaw of one that is not frozen with EINVAL. Breenix freezes BreenFS and answers EOPNOTSUPP for its other filesystems. Hosts without the requests answer ENOTTY.

## Related

[mount(8)](mount.md), sync(2)

[Manual page](../../userland/man/pages/man8/fsfreeze.8) · [All commands](README.md)
