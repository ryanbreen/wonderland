<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/cksum.1. Do not edit it by hand. -->

# cksum

Compute checksums or verify saved digests.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [57 test cases](../../userland/cksum/suite).

> [!NOTE]
> **Limits:** SM3 is refused. Verification excludes bsd, sysv, crc, crc32b and NUL records. Do not use `--tag`, `-b` or `-t` with `-c`. `--raw` and `--base64` conflict. Use `--untagged` for text mode.

## Examples

Print the SHA-256 digest of a file.

```sh
cksum -a sha256 data
```

## Usage

```
cksum [OPTION]... [FILE]...
```

With no algorithm print a CRC and byte count. A dash or no files selects standard input.

## Options

- **`-a NAME`**, **`-l BITS`**\
  Choose bsd, sysv, crc, crc32b, md5, sha1, sha224, sha256, sha384, sha512, sha2, sha3 or blake2b. For sha2 and sha3 choose 224, 256, 384 or 512 bits. BLAKE2b accepts whole bytes through 512 bits.

- **`--base64`**, **`--raw`**, **`--untagged`**, **`--debug`**\
  Encode a digest in base64, emit bytes for one input, put the digest first, or name on standard error the processor instruction that computes the default CRC.

- **`-b`**, **`-t`**, **`--tag`**, **`-z`**\
  Mark binary files with an asterisk or text files with a space. Use `--tag` to include the algorithm or `-z` to output literal names terminated by NUL.

- **`-c`**, **`--check`**\
  Read a checksum list, recompute the named files and report mismatches. Use `--ignore-missing` to skip absent files.

- **`--quiet`**, **`--status`**, **`--strict`**, **`-w`**\
  Hide successful checks, rely on exit status alone, fail on malformed records or warn with their line numbers. The last of `--quiet`, `--status`, and `-w` decides.

## Related

[sha256sum(1)](sha256sum.md), [b2sum(1)](b2sum.md)

[Manual page](../../userland/man/pages/man1/cksum.1) · [All commands](README.md)
