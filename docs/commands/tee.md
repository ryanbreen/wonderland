<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/tee.1. Do not edit it by hand. -->

# tee

Copy standard input to files and standard output.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [8 test cases](../../userland/tee/suite).

> [!NOTE]
> **Limits:** Input is read in parts of up to 32 KiB, so with `-a` the parts of a file that is named twice are longer than those of the original, which takes 8 KiB at a time.

## Examples

Add to a file, and show the text as well.

```sh
cat notes | tee -a archive
```

## Usage

```
tee [OPTION]... [FILE]...
```

Each file receives a copy of the same stream. Opening an existing file normally discards its previous contents.

## Options

- **`-a`**, **`-i`**\
  Append to files or ignore interrupt signals.

- **`-p`**, **`--output-error[=MODE]`**\
  Keep other outputs going after a broken pipe with `-p`. Select warn or exit for write errors, or warn-nopipe or exit-nopipe to exempt pipe failures.

## Related

[cat(1)](cat.md)

[Manual page](../../userland/man/pages/man1/tee.1) · [All commands](README.md)
