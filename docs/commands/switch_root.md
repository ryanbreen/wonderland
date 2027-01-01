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

The old root is emptied only if it is certain that its files are nobody else's: `switch_root` is process 1 of the first PID namespace, as at boot, and the old root is a tmpfs or a ramfs that is mounted whole, and nowhere else. No file system that can take its files from folders of another one, such as an overlay, may be mounted either. In every other case the old root stays as it is, without a message. Only what process 1 sees at that moment counts: a program that was started in the initramfs with a mount namespace of its own, and that still needs files there, has to end before `switch_root` runs.

NEWROOT can be a mount of its own only: the old root stays as it is too if NEWROOT is one of its folders, mounted on itself with mount `--bind`.

What is mounted in the old root is left alone, and no symbolic link is followed. A file that cannot be deleted is a warning, and INIT runs.

## Options

```
-h, --help
-V, --version
```

[Manual page](../../userland/man/pages/man8/switch_root.8) · [All commands](README.md)
