<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/sync.1. Do not edit it by hand. -->

# sync

Flush pending writes to storage.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [13 test cases](../../userland/sync/suite).

[Where it works](#where-it-works) says how the systems differ.

## Examples

Write the data of one file to the disk now.

```sh
sync -d report
```

## Usage

```
sync [-d | -f] [FILE]...
```

With no files request a system-wide flush. With paths, open each named object and flush it. A missing name causes an error.

## Options

- **`-d`**, **`--data`**\
  Flush file data and the metadata needed to retrieve it. Supply at least one path.

- **`-f`**, **`--file-system`**\
  Request a filesystem flush. On Linux and Breenix this flushes the filesystem that holds each path. Other systems have no such call, so there it flushes all mounts. This mode conflicts with `-d`.

## Where it works

On macOS a disk device, such as `/dev/disk4`, has its own cache flushed too. The system allows that only for a disk that can be opened for writing. For a disk in use, sync flushes what the system holds, and leaves the disk's cache.

## Related

[dd(1)](dd.md)

[Manual page](../../userland/man/pages/man1/sync.1) · [All commands](README.md)
