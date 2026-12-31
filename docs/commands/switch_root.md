<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/switch_root.8. Do not edit it by hand. -->

# switch\_root

Transfer control to a mounted root.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 1 of its [3 test cases](../../userland/switch_root/suite).

## Usage

```
switch_root NEWROOT INIT [ARG]...
```

For initial boot only. Move the mounted proc, dev, sys, and run trees under NEWROOT, move that mount over the old root, change root, delete what the old root holds, and execute INIT. The memory of an initramfs is free again after that.

A handoff can leave mounts moved even if INIT fails.

The old root is emptied only if all of this is true, and otherwise it stays as it is:

- It is a tmpfs or a ramfs, so its files are only in memory.
- No other mount shows the same file system. NEWROOT can be a folder of the old root that is mounted on itself with mount `--bind`, and its files stay.
- `switch_root` has the process ID 1, as at boot.

What is mounted in the old root is left alone, and no symbolic link is followed. A file that cannot be deleted is a warning, and INIT runs.

## Options

```
-h, --help
-V, --version
```

[Manual page](../../userland/man/pages/man8/switch_root.8) · [All commands](README.md)
