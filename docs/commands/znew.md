<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/znew.1. Do not edit it by hand. -->

# znew

Convert compress files to gzip.

Compared with **GNU Gzip 1.13**, the version in Debian 13, in 3 of its [6 test cases](../../userland/znew/suite).

## Usage

```
znew [OPTION]... FILE.Z...
```

Replace each .Z stream with a `.gz` file. A gzip stream renamed to .Z can also be recompressed. Conversion uses no uncompressed temporary file.

## Options

- **`-f`**\
  Replace an existing destination after conversion succeeds.

- **`-t`**\
  Verify the new stream before removing the source.

- **`-K`**\
  Verify and retain the original instead if it uses fewer disk blocks.

- **`-9`**\
  Use the highest compression level.

- **`-v`**\
  Report the change in size.

[Manual page](../../userland/man/pages/man1/znew.1) · [All commands](README.md)
