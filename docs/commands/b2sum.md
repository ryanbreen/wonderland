<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/b2sum.1. Do not edit it by hand. -->

# b2sum

Compute or verify BLAKE2b file digests.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [11 test cases](../../userland/b2sum/suite).

> [!NOTE]
> **Limits:** Verification refuses `-z`, `-b`, `-t` and `--tag`. The `--tag` and `--text` options conflict. For `--raw`, `--untagged` or an algorithm choice with `-a` use cksum.

## Examples

Check files against the digests in a list.

```sh
b2sum -c sums
```

## Usage

```
b2sum [OPTION]... [FILE]...
```

Read each file as bytes and print its BLAKE2b digest with its name. A dash or no file selects standard input. Save the output to check the same files later.

## Options

- **`-l BITS`**, **`--length=BITS`**\
  Choose a digest length in whole bytes up to 512 bits.

- **`-b`**, **`-t`**, **`--tag`**, **`-z`**\
  Mark binary files with an asterisk or text files with a space. Use `--tag` to include the algorithm or `-z` to output literal names terminated by NUL.

- **`-c`**, **`--check`**\
  Read a checksum list, recompute the named files and report mismatches. Use `--ignore-missing` to skip absent files.

- **`--quiet`**, **`--status`**, **`--strict`**, **`-w`**\
  Hide successful checks, rely on exit status alone, fail on malformed records or warn with their line numbers. The last of `--quiet`, `--status`, and `-w` decides.

## Related

[cksum(1)](cksum.md)

[Manual page](../../userland/man/pages/man1/b2sum.1) · [All commands](README.md)
