<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/shred.1. Do not edit it by hand. -->

# shred

Overwrite files in place.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [11 test cases](../../userland/shred/suite).

## Examples

Overwrite a file, and then remove it.

```sh
shred -u secrets
```

Overwrite a disk once with random bytes, and once with zeros, and show each pass.

```sh
shred -v -n1 -z /dev/sdb
```

## Usage

```
shred [OPTION]... FILE...
```

Write over the contents of each file, three times with random bytes by default. A dash selects the file attached to standard output, which may not be open for appending. A FILE can be a disk, and then all of it is written.

Overwriting affects all hard links. Copies can survive in snapshots, on copy-on-write filesystems, and on devices that remap writes.

## Options

- **`-n`**, **`--iterations=N`**\
  Make N passes. With more than three, fixed patterns are written between random passes, in a new order each time.

- **`-z`**, **`--zero`**\
  Add a final pass of zero bytes.

- **`-u`**, **`--remove[=HOW]`**\
  Truncate and remove the file after successful overwriting. Use unlink to remove the entry directly, wipe to shorten its name before removal, or wipesync to also synchronize each directory change. The default is wipesync. HOW can be shortened.

- **`-v`**, **`--verbose`**\
  Report each pass, with the first three bytes of its pattern, and each removal step on standard error.

- **`-x`**, **`--exact`**\
  Keep the exact file length. By default each pass covers the entire final block.

- **`-s`**, **`--size=SIZE`**\
  Overwrite the first SIZE bytes. SIZE can be hexadecimal after 0x, or octal after 0. The suffix K, M, G, T, P, E, Z, Y, R, or Q counts powers of 1024, and so does KiB. KB and KD count powers of 1000. The suffix b is 512 bytes, B is 1024, and c is 1.

- **`-f`**, **`--force`**\
  If a file cannot be opened for lack of permission, make it writable for its owner alone, and try again.

- **`--random-source=FILE`**\
  Read the bytes of the random passes from FILE. It is an error when FILE ends.

## Notes

GNU shred writes to a device without a size, such as `/dev/null`, without end. This one refuses it unless `-s` is given.

With more than three passes, GNU shred also draws the order of its patterns from the `--random-source` file. This one always draws it from the system, so the order differs, and the file can last for more passes.

[Manual page](../../userland/man/pages/man1/shred.1) · [All commands](README.md)
