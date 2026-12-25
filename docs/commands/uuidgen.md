<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/uuidgen.1. Do not edit it by hand. -->

# uuidgen

Generate UUIDs in canonical text form.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [6 test cases](../../userland/uuidgen/suite).

## Examples

Print a random identifier.

```sh
uuidgen
```

Print the one that always belongs to a name.

```sh
uuidgen -s -n @dns -N example.com
```

## Usage

```
uuidgen [OPTION]...
```

Print one lowercase UUID per line. With no options, use random bytes.

## Options

- **`-r`**\
  Select random version 4.

- **`-t`**\
  Use the current time, a random clock sequence, and a random multicast node identifier for version 1.

- **`-6`**, **`-7`**\
  Put the time first for chronological sorting. Version 6 uses Gregorian ticks. Version 7 uses Unix milliseconds.

- **`-m`**, **`-s`**\
  Select version 3 (MD5) or version 5 (SHA-1). Both need a namespace and a name. The same inputs reproduce the same identifier.

- **`-n NS`**\
  Supply a namespace UUID or use `@dns`, `@url`, `@oid`, or `@x500`.

- **`-N NAME`**\
  Supply the bytes to hash after the namespace.

- **`-x`**\
  Read NAME as pairs of hexadecimal digits.

- **`-C N`**\
  Generate N identifiers.

## Standards

RFC 9562.

[Manual page](../../userland/man/pages/man1/uuidgen.1) · [All commands](README.md)
