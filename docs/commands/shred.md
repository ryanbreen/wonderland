<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/shred.1. Do not edit it by hand. -->

# shred

Overwrite files in place.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [4 test cases](../../userland/shred/suite).

## Examples

Overwrite a file, and then remove it.

```sh
shred -u secrets
```

## Usage

```
shred [OPTION]... FILE...
```

Write random bytes to each file in three passes by default. A dash selects the file attached to standard output. Overwriting affects all hard links. Copies can survive in snapshots, on copy-on-write filesystems, and on devices that remap writes.

## Options

- **`-n N`**\
  Set the number of overwrite passes.

- **`-z`**\
  Add a final pass of zero bytes.

- **`-u`**, **`--remove[=HOW]`**\
  Truncate and remove the file after successful overwriting. Use unlink to remove the entry directly, wipe to shorten its name before removal, or wipesync to also synchronize each directory change. The default is wipesync.

- **`-v`**\
  Report each pass and removal step on standard error.

- **`-x`**\
  Keep the exact file length. By default the last pass covers the entire final block, as do earlier passes.

- **`-s SIZE`**\
  Overwrite the first SIZE bytes. A suffix such as K selects units of 1024.

- **`-f`**\
  Try to grant owner write access if opening fails for lack of permission.

- **`--random-source FILE`**\
  Read the overwrite bytes from FILE.

[Manual page](../../userland/man/pages/man1/shred.1) · [All commands](README.md)
