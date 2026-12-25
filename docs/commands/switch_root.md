<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/switch_root.8. Do not edit it by hand. -->

# switch\_root

Transfer control to a mounted root.

Compared with **util-linux 2.41.5**, the version in Debian 13, in 1 of its [3 test cases](../../userland/switch_root/suite).

## Usage

```
switch_root NEWROOT INIT [ARG]...
```

For initial boot only. Move the mounted proc, dev, sys, and run trees under NEWROOT, move that mount over the old root, change root, and execute INIT. This implementation leaves the old root contents intact. A handoff can leave mounts moved even if INIT fails.

## Options

```
-h, --help
-V, --version
```

[Manual page](../../userland/man/pages/man8/switch_root.8) · [All commands](README.md)
