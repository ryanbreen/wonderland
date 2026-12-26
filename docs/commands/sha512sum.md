<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/sha512sum.1. Do not edit it by hand. -->

# sha512sum

Compute or verify SHA-512 file digests.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [7 test cases](../../userland/sha512sum/suite).

> [!NOTE]
> **Limits:** Verification refuses `-z`, `-b`, `-t` and `--tag`. The `--tag` and `--text` options conflict. For `--raw`, `--untagged` or an algorithm choice with `-a` use cksum.

## Examples

Check files against the digests in a list.

```sh
sha512sum -c sums
```

## Usage

```
sha512sum [OPTION]... [FILE]...
```

Read each file as bytes and print its SHA-512 digest with its name. A dash or no file selects standard input. Save the output to check the same files later.

## Options

- **`-b`**, **`-t`**, **`--tag`**, **`-z`**\
  Mark binary files with an asterisk or text files with a space. Use `--tag` to include the algorithm or `-z` to output literal names terminated by NUL.

- **`-c`**, **`--check`**\
  Read a checksum list, recompute the named files and report mismatches. Use `--ignore-missing` to skip absent files.

- **`--quiet`**, **`--status`**, **`--strict`**, **`-w`**\
  Hide successful checks, rely on exit status alone, fail on malformed records or warn with their line numbers. The last of `--quiet`, `--status`, and `-w` decides.

## Related

[cksum(1)](cksum.md)

[Manual page](../../userland/man/pages/man1/sha512sum.1) · [All commands](README.md)
