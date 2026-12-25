<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/isosize.8. Do not edit it by hand. -->

# isosize

Measure an ISO 9660 volume.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [3 test cases](../../userland/isosize/suite).

## Usage

```
isosize [-x] [-d NUMBER] IMAGE...
```

Read the primary volume descriptor and multiply its block count by its logical block size. Trailing padding does not contribute. Use `-d` to divide the byte count or `-x` to show both factors.

## Options

```
-x, --sectors
-d ARG, --divisor ARG
-h, --help
-V, --version
```

[Manual page](../../userland/man/pages/man8/isosize.8) · [All commands](README.md)
